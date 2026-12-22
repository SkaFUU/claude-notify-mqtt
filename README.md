# Claude Notify MQTT

Get a push notification on your phone when **Claude Code** is **done** or **waiting for your input**. It works through **MQTT** and **Home Assistant**.

Windows, macOS and Linux are supported. Each download is a single small program, with no runtime or installer.

*Deutsche Kurzanleitung: [weiter unten](#deutsch).*

![Tray menu](docs/menu-en.png)

## How it works

Claude Code runs a hook for every prompt, permission question and finished answer. The hook hands the event on and exits immediately, so Claude never waits.

There are two modes. You can use either one, or both.

| Mode | How | Good for |
|---|---|---|
| **Tray program** | `hook` → local pipe/socket → tray program → MQTT | Desktop use: a tray icon and menu, switches synced live, *unavailable* in HA when it stops |
| **Hook-only** (`direct`) | `hook` → short detached sender → MQTT | Servers, WSL, Raspberry Pi, or no tray wanted. No background program at all |

In **hook-only** mode each event opens a short MQTT session in the background (≈0.2 s). That session reads switch changes made in Home Assistant and then publishes the status and the event. With `direct` enabled, the hook uses the tray program when it runs and falls back to hook-only when it doesn't.

## Features

- **Events**: `waiting` (permission prompt, question) and `done` (Claude finished its turn).
- **On/off from both sides**: the tray menu and Home Assistant switches control notifications, event types and the minimum duration.
- **"Done" only after X minutes of work**, so quick answers don't buzz your phone. Default: 2 minutes.
- **Home Assistant discovery** (on by default, switchable). A device *Claude Code (&lt;PC&gt;)* appears with sensors, an event entity, switches and a number. Plain MQTT works too (Node-RED, ioBroker, openHAB …).
- **Ready-made automation**: the tray menu copies a Home Assistant automation for this PC (*Info / topics → Copy HA automation*). The command `claude-notify-mqtt automation` prints it.
- **Choose sessions**: the *Sessions* menu lists the sessions of the last 14 days. Untick one and it sends nothing more (no status, no event), e.g. only *AgrarOpen Planning* buzzes your phone. Command line: `claude-notify-mqtt mute "<name>"` / `unmute`.
- **Updates in the app**: the tray program checks GitHub for a new release (at start and every 6 hours). *Updates → Install* downloads it, checks the SHA-256 sum and restarts with the new version. Optional: install automatically (never while Claude is working). Home Assistant shows an **update entity** and can install from there. Command line: `claude-notify-mqtt update`.
- **Answer from the phone** (opt-in): while you are *away*, permission questions go to your phone with **Allow / Deny** buttons (0.5.0). Since 0.6.0 also choice questions (tap an option or type an answer) and **"done – continue?"** after Claude finishes (*Continue*, *Done*, or type the next instruction). See [below](#answer-from-the-phone-opt-in).
- **Test notification** from the menu or with `claude-notify-mqtt test`.
- **Privacy**: only the project name (git repo or folder name), the session name if you renamed the session, and the first sentence of Claude's last answer are sent. Markdown and code are stripped, paths are cut down to file names, and the text is limited to 120 characters. Prompts, file contents and full paths are never sent. The update check only asks the GitHub API for the latest release; switch it off with `update_check=false`.
- **Password storage**: on Windows it is encrypted with DPAPI. On macOS/Linux the settings file is readable only by you (mode 0600).
- English and German UI, following the system language.

## Install

Download your file from [Releases](https://github.com/SkaFUU/claude-notify-mqtt/releases):

| System | File |
|---|---|
| Windows 10/11 | `claude-notify-mqtt-windows-x64.exe` |
| macOS (Apple Silicon + Intel) | `claude-notify-mqtt-macos-universal.tar.gz` |
| Linux desktop (x64 / arm64) | `claude-notify-mqtt-linux-<arch>-tray.tar.gz` (needs GTK 3 + libayatana-appindicator) |
| Linux server, WSL, Raspberry Pi | `claude-notify-mqtt-linux-<arch>-cli.tar.gz` (hook-only, no GUI libraries) |

### Windows

1. Put the exe somewhere permanent, e.g. `%LOCALAPPDATA%\Programs\claude-notify-mqtt\claude-notify-mqtt.exe`.
2. Register the hooks. In PowerShell, from that folder:
   ```powershell
   Start-Process .\claude-notify-mqtt.exe -ArgumentList install-hooks -Wait -NoNewWindow -RedirectStandardOutput "$env:TEMP\hooks.txt"; Get-Content "$env:TEMP\hooks.txt"
   ```
3. Start the exe. The settings window opens on first start: enter your broker and your MQTT login.
4. Optional: tick **Start with Windows** in the tray menu.

![Settings](docs/settings-en.png)

### macOS / Linux

```sh
mkdir -p ~/.local/bin && tar -xzf claude-notify-mqtt-*.tar.gz -C ~/.local/bin
claude-notify-mqtt install-hooks
claude-notify-mqtt config set host=homeassistant.local user=claude
printf '%s' 'your-mqtt-password' | claude-notify-mqtt config password
claude-notify-mqtt test            # sends a test notification
```

That is all you need for **hook-only** mode (`direct=true` is the default on macOS/Linux).

For the **tray program**, start `claude-notify-mqtt` without arguments. Then tick *Start at login* in its menu. *Open settings file …* opens the settings in your editor, and changes are applied automatically.

On macOS the downloaded file may be blocked by Gatekeeper. Allow it once with `xattr -d com.apple.quarantine ~/.local/bin/claude-notify-mqtt`.

### About the hooks

`install-hooks` adds `UserPromptSubmit`, `Notification` and `Stop` hooks to `~/.claude/settings.json`, plus `PermissionRequest`, `PreToolUse` (only for `AskUserQuestion`) and a second `Stop` hook for answering from the phone (they end at once unless you are *away* with `remote_answer=true`):
- It makes a backup first.
- It keeps your other settings and hooks.
- It prints the file before and after.

The hooks use the exec form (path of the program + `args`), so no shell is involved. That needs a recent Claude Code; tested with 2.1.330. Hooks take effect in **new** Claude Code sessions: in the terminal, the IDE extensions and the desktop app, as long as Claude runs locally. To remove them, run `claude-notify-mqtt uninstall-hooks`.

## Settings

| Key | Default | Meaning |
|---|---|---|
| `host`, `port` | `homeassistant.local`, `1883` | MQTT broker |
| `user`, `password` | – | MQTT login (use `config password`, reads stdin) |
| `tls` | `false` | TLS (port usually `8883`); the certificate is checked against the system store |
| `topic_base` | `claude_notify_mqtt/<pc>` | base of all topics |
| `discovery`, `discovery_prefix` | `true`, `homeassistant` | Home Assistant discovery |
| `direct` | Windows `false`, else `true` | hook-only mode when no tray program runs |
| `notifications`, `notify_waiting`, `notify_done`, `done_min` | `true`, `true`, `true`, `2` | the switches (also in menu and HA) |
| `muted_sessions` | empty | session names that send nothing (`config set muted_sessions="A,B"`, or the *Sessions* menu) |
| `update_check`, `auto_update` | `true`, `false` | look for new releases / install them automatically (tray program) |
| `remote_answer`, `away` | `false`, `false` | answer permissions, choice questions and "continue?" from the phone / you are away right now |
| `send_details` | `false` | include the command or file name in the question (secrets masked) |
| `answer_wait_s` | `300` | how long to wait for the phone (30–1800 s), then the normal dialog |
| `away_idle_min` | `0` | away automatically after X minutes without input (Windows tray, 0 = off) |

Ways to change them:
- **Windows**: the settings window.
- **Everywhere**: `claude-notify-mqtt config set key=value …`.
- **Directly in the file**, shown by `claude-notify-mqtt config path`:
  - Windows `%APPDATA%\claude-notify-mqtt\config.json`
  - macOS `~/Library/Application Support/claude-notify-mqtt/config.json`
  - Linux `~/.config/claude-notify-mqtt/config.json`

## Home Assistant

You need the **Mosquitto broker** add-on and the **MQTT** integration. Create a Home Assistant user for MQTT (e.g. `claude`).

### Entities

`<pc>` is the computer name in lower case.

| Entity | Content |
|---|---|
| `sensor.claude_code_<pc>_status` | `idle` / `working` / `waiting` / `done`; attributes `project`, `session_title`, `name`, `text`, `session`, `time`, `duration_min`, `title`, `message` |
| `sensor.claude_code_<pc>_last_message` | e.g. `my-project: waiting – Claude needs your permission to use Bash` |
| `event.claude_code_<pc>_event` | event types `waiting`, `done`, same attributes |
| `switch.claude_code_<pc>_notifications` | master on/off |
| `switch.claude_code_<pc>_notify_waiting` / `_notify_done` | which events are reported |
| `number.claude_code_<pc>_done_after_min` | minimum working minutes before `done` (0–240) |
| `switch.claude_code_<pc>_away` | away: questions go to the phone (only with `remote_answer`) |
| `update.claude_code_<pc>_update` | installed / latest version, *Install* button (tray program only) |

The **event** fires only when all three hold:
- notifications are on
- the event type is enabled
- for `done`, the minimum duration is reached

The status sensor always updates.

Special cases:
- An unknown duration counts as long enough. This happens when the program started during a task.
- Claude's idle reminder after a `done` is not reported again.

`title` and `message` are ready-made, translated texts, e.g. title `✅ my-project: done`, message `All tests pass.`

**Renamed sessions**: if you renamed a Claude Code session (e.g. *AgrarOpen Planning*), that name is used instead of the project name (`name`, `title`, last message), so several sessions of the same project can be told apart. `project` always holds the folder/repo name, `session_title` the renamed title (empty if not renamed).

### Automation (phone notification)

The easiest way: in the tray menu choose **Info / topics → Copy HA automation (template)**, or run `claude-notify-mqtt automation`. Then in Home Assistant:
1. Go to *Settings → Automations → Create → ⋮ → Edit in YAML*.
2. Paste the template.
3. Replace `notify.mobile_app_YOUR_PHONE` with your phone. You find its name under *Developer tools → Actions* when you type `notify.mobile_app`.

```yaml
alias: Claude Code → phone
mode: queued
triggers:
  - trigger: state
    entity_id: event.claude_code_mypc_event
    not_from: [unavailable, unknown]
    not_to: [unavailable, unknown]
actions:
  - action: notify.mobile_app_YOUR_PHONE
    data:
      title: "{{ trigger.to_state.attributes.title }}"
      message: "{{ trigger.to_state.attributes.message }}"
      data:
        tag: "claude-{{ trigger.to_state.attributes.project }}"
        priority: high
        ttl: 0
        push:
          interruption-level: time-sensitive
```

`tag` makes a newer notification of the same project replace the older one.

### Answer from the phone (opt-in)

When you are away from the PC, Claude can ask you on your phone:
- **Permissions**: buttons **Allow** and **Deny**.
- **Choice questions** (`AskUserQuestion`, 0.6.0+): up to 3 options appear as buttons; otherwise the options are listed with numbers and you tap **Reply …** and type the number(s) (e.g. `2` or `1 3` for multiple choice) or your own answer. Several questions come one after another.
- **"done – continue?"** (0.6.0+): when Claude finishes, the phone shows the end of its answer with **Continue**, **Instruction …** (type what to do next) and **Done**. *Continue* tells Claude to go on with the next step it suggested.

**Setup (once)**

You need the Home Assistant **Companion app** on your phone (Android or iOS), the normal setup above, and version 0.5.0 or newer (0.6.0 for questions and "continue?").

1. **Switch it on**: tray menu **Answer from the phone → Switch on**. Without the tray program: `claude-notify-mqtt config set remote_answer=true` and then `claude-notify-mqtt install-hooks`. This registers the `PermissionRequest`, `PreToolUse` and second `Stop` hook. **Restart your Claude Code sessions** afterwards; running sessions don't know the new hooks.

**Updating from 0.5.x**: paste the automation again (step 3, it changed), and restart your Claude sessions. The tray program registers the new hooks by itself on start; without it run `claude-notify-mqtt install-hooks`.
2. **Optional: show the command**: menu **Include command / file name** (`send_details=true`). Without it the phone shows only the session name and the tool (e.g. `Bash`).
3. **Automation in Home Assistant**: menu **Answer from the phone → Copy HA automation for answers**, or `claude-notify-mqtt automation answers`. In Home Assistant: *Settings → Automations → Create automation → ⋮ → Edit in YAML*, replace everything with the template, replace `notify.mobile_app_YOUR_PHONE` (2×) with your phone (*Developer tools → Actions*, type `notify.mobile_app`), save. The template already contains your PC's topics.
4. **Test**: switch on *Away* (menu or Home Assistant) and let Claude do something that needs permission, e.g. ask it to run `git status`. The question appears on the phone; tap *Allow*. Switch *Away* off again.

**Daily use**: when you leave, switch on **Away**:
- tray menu **Answer from the phone → Away**,
- `switch.claude_code_<pc>_away` in Home Assistant (dashboard, or an automation, see below),
- or automatically after X minutes without keyboard/mouse input (menu *Away automatically after*, Windows; it switches off again when you are back).

While *away* is off, nothing changes: the normal dialog appears at once.

<details>
<summary>Template: answer automation (generated for a PC named <code>mypc</code>)</summary>

```yaml
alias: Claude Code → phone (answers)
description: Answer Claude Code on the phone – permissions, choice questions, continue? (Claude Notify MQTT 0.6)
mode: parallel
triggers:
  - trigger: mqtt
    topic: claude_notify_mqtt/mypc/request
    id: request
  - trigger: event
    event_type: mobile_app_notification_action
    id: action
actions:
  # replace notify.mobile_app_YOUR_PHONE (2×)
  - choose:
      - conditions:
          - condition: trigger
            id: request
          - "{{ trigger.payload_json.kind != 'closed' }}"
        sequence:
          - action: notify.mobile_app_YOUR_PHONE
            data:
              title: "{{ trigger.payload_json.title }}"
              message: "{{ trigger.payload_json.message }}"
              data:
                tag: "{{ trigger.payload_json.tag }}"
                actions: "{{ trigger.payload_json.actions }}"
                priority: high
                ttl: 0
                push:
                  interruption-level: time-sensitive
      - conditions:
          - condition: trigger
            id: request
          - "{{ trigger.payload_json.kind == 'closed' }}"
        sequence:
          - action: notify.mobile_app_YOUR_PHONE
            data:
              message: clear_notification
              data:
                tag: "{{ trigger.payload_json.tag }}"
      - conditions:
          - condition: trigger
            id: action
          - "{{ trigger.event.data.action.startswith('CLNM|mypc|') }}"
        sequence:
          - action: mqtt.publish
            data:
              topic: "claude_notify_mqtt/mypc/answer/{{ trigger.event.data.action.split('|')[2] }}"
              payload: >-
                {% set a = trigger.event.data.action.split('|')[3] %}{{ 't:' ~ (trigger.event.data.reply_text | default('')) if a == 'reply' else a }}
```

Better copy it from the menu: it then holds your own PC name.
</details>

<details>
<summary>Example: away when you leave home</summary>

```yaml
alias: Claude Code away when leaving home
triggers:
  - trigger: state
    entity_id: person.YOU
actions:
  - action: "switch.turn_{{ 'off' if trigger.to_state.state == 'home' else 'on' }}"
    target:
      entity_id: switch.claude_code_mypc_away
```
</details>

How it works:
- Only while *away* does the hook wait for the phone. Otherwise it returns at once and the normal dialog appears.
- No answer within `answer_wait_s` (default 5 minutes), *away* switched off, or broker unreachable: the normal dialog appears on the PC. The notification on the phone is removed.
- Deny tells Claude it was denied on the phone; Claude continues without that step.
- Choice questions: if one of them gets no answer, the normal dialog appears on the PC. All questions together wait at most 30 minutes.
- "continue?": *Done* or no answer ends the turn as usual. While away, this replaces the normal "done" notification. Claude Code allows at most 8 "continue" in a row.
- Plan approval (`ExitPlanMode`) is not sent; it stays on the PC.
- Every question has its own random ID (128 bit). Only an answer to that ID counts, and only once.

What is sent for choice questions: the question and its options. For "continue?": the first sentence of Claude's answer, with `send_details=true` its last lines (up to 400 characters, code blocks and tables left out). For permissions: the session name, the tool name (e.g. `Bash`) and, only with `send_details=true`, a short detail: the command for Bash/PowerShell, the file name for file tools, the host for web fetches. Passwords, tokens, keys and auth headers are replaced by `•••`, URLs are cut to the host, paths to the file name, everything to 150 characters.

**Recommended: restrict the MQTT user.** Anyone who may publish to `claude_notify_mqtt/<pc>/answer/…` can answer questions. In the Mosquitto add-on, give the Claude user only its own topics. Add-on options: `customize: {active: true, folder: mosquitto}`, then create `/share/mosquitto/acl.conf`:

```
acl_file /share/mosquitto/accesscontrollist
```

and `/share/mosquitto/accesscontrollist`. Replace `claude` with your MQTT user and `mypc` with the node name from *Info / topics* (one line pair per PC):

```
user homeassistant
topic readwrite #

user addons
topic readwrite #

user claude
topic readwrite claude_notify_mqtt/mypc/#
topic readwrite homeassistant/+/claude_notify_mqtt_mypc/#
```

**Careful**: with an ACL file, every MQTT user without lines in it loses access. Add your other devices (Shelly, Zigbee2MQTT …) too. Restart the add-on and check that everything in Home Assistant still updates.

## MQTT topics

![Info menu](docs/info-en.png)

| Topic | Payload | Retained |
|---|---|---|
| `<base>/availability` | `online` / `offline` (last will of the tray program) | yes |
| `<base>/status` | `idle` / `working` / `waiting` / `done` | yes |
| `<base>/status/attributes` | JSON: `project`, `session_title`, `name`, `text`, `session`, `time`, `duration_min`, `title`, `message` | yes |
| `<base>/last_message` | text | yes |
| `<base>/event` | JSON like the attributes plus `event_type` (`waiting` / `done`) | no |
| `<base>/notifications`, `<base>/notify_waiting`, `<base>/notify_done` | `ON` / `OFF` | yes |
| `<base>/done_after_min` | minutes | yes |
| `<base>/<switch or done_after_min>/set` | commands (`ON`/`OFF`, number). Retained commands are applied once and then cleared. | – |
| `<base>/update` | JSON: `installed_version`, `latest_version`, `release_url`, `release_summary`, `in_progress` (tray program) | yes |
| `<base>/update/set` | `install` installs the latest release | – |
| `<base>/away` | `ON` / `OFF` (only with `remote_answer`) | yes |
| `<base>/request` | JSON `kind: permission` / `question` / `continue` (`id`, `name`, `project`, `title`, `message`, `tag`, `expires`, `actions`; permission also `tool`, `detail`; question also `multi`) or `kind: closed` (`id`, `tag`) | no |
| `<base>/answer/<id>` | from Home Assistant: permission `allow` / `deny`; question `a<n>` (option n, from 0) or `t:<text>` (number(s) from 1 or own answer); continue `continue` / `stop` / `t:<instruction>` | no |

In hook-only mode Home Assistant sends the commands retained and shows the switches optimistically. The commands are applied on the next event.

## Command line

```
claude-notify-mqtt                          start the tray program
claude-notify-mqtt install-hooks [file]     register the hooks in ~/.claude/settings.json
claude-notify-mqtt uninstall-hooks [file]   remove them again
claude-notify-mqtt config show|path         show the settings / the settings file
claude-notify-mqtt config set key=value …   change settings
claude-notify-mqtt config password          read the MQTT password from stdin
claude-notify-mqtt test [waiting|done]      send a test notification (ignores the switches)
claude-notify-mqtt automation               print the Home Assistant automation template
claude-notify-mqtt automation answers       print the automation for answering from the phone
claude-notify-mqtt mute "<session name>"    no notifications from this session
claude-notify-mqtt unmute ["<session name>"]  notifications again (no name = all)
claude-notify-mqtt update [--check]         install the latest release from GitHub (restarts the tray program)
claude-notify-mqtt quit                     end a running tray program cleanly
claude-notify-mqtt hook <prompt|notification|stop|permission|question|continue>   used by Claude Code (hook JSON on stdin)
```

On Windows the exe has no console of its own. In PowerShell, use `Start-Process … -Wait -NoNewWindow -RedirectStandardOutput <file>` as in the install step, or run it from `cmd`.

## Platform status

- **Windows**: tested manually, with real Claude Code sessions and a test broker.
- **macOS and Linux**: every release is built and tested in [GitHub Actions](.github/workflows/build.yml): unit tests, hook-only mode and the tray program against a local test broker. Feedback from real desktops is welcome.

## Development

```sh
cargo test --bin claude-notify-mqtt                 # unit tests
cargo run --example testbroker                      # test broker on 127.0.0.1:18830 (test/test123), prints every message
cargo run --example mqttpub -- <topic> <payload> [port] [r]   # simulate Home Assistant ("r" = retained)
cargo build --release --no-default-features         # hook-only build without tray (no GUI libraries)
ci/smoke.sh <binary> <testbroker> [tray]            # smoke test (Linux/macOS)
```

Environment variables:
- `CLAUDE_NOTIFY_INSTANCE=test` gives a separate test instance (pipe/socket, topics).
- `CLAUDE_NOTIFY_DIR=<dir>` uses its own settings and state.
- `CLAUDE_NOTIFY_LANG=en|de` forces the language.
- `CLAUDE_NOTIFY_PCNAME=…` overrides the PC name.

Windows screenshots without input: `CLAUDE_NOTIFY_DEVMENU=x,y[,n]`, `CLAUDE_NOTIFY_DEVSETTINGS=1`.

## License

MIT. This is a community project, not affiliated with Anthropic.

---

<a id="deutsch"></a>
## Deutsch

![Menü](docs/menu-de.png)

Mit diesem Programm bekommst du eine Push-Nachricht aufs Handy, wenn **Claude Code fertig ist** oder **auf deine Eingabe wartet**. Es läuft über **MQTT** und **Home Assistant**, unter Windows, macOS und Linux. Die Oberfläche ist auf Deutsch, sobald das System auf Deutsch eingestellt ist.

**Zwei Betriebsarten**
- **Taskleisten-Programm**: mit Symbol und Menü. Die Schalter wirken in beide Richtungen, also im Menü und in Home Assistant. Ist das Programm beendet, zeigt Home Assistant „nicht verfügbar“.
- **Ohne Hintergrundprogramm** (`direct`): Bei jedem Ereignis sendet ein kurzer Hintergrundprozess die Meldung selbst. Das passt für Server, WSL und den Raspberry Pi. Schalter aus Home Assistant werden beim nächsten Ereignis übernommen.

**Installation unter Windows**
1. `claude-notify-mqtt-windows-x64.exe` herunterladen und z. B. nach `%LOCALAPPDATA%\Programs\claude-notify-mqtt\` legen.
2. Hooks eintragen: den PowerShell-Befehl aus dem englischen Abschnitt oben ausführen. Vorher wird eine Sicherung angelegt, bestehende Einträge bleiben erhalten.
3. Das Programm starten. Im Einstellungsfenster Broker und MQTT-Benutzer eintragen. Das Passwort wird mit DPAPI verschlüsselt gespeichert.
4. Optional „Mit Windows starten“ anhaken.

**Installation unter macOS/Linux**: wie oben im englischen Abschnitt, mit `install-hooks`, `config set …` und `config password`.

**Automatisierung**: Im Menü *Info / Topics → HA-Automatisierung kopieren (Vorlage)* wählen, oder `claude-notify-mqtt automation` ausführen. Dann in Home Assistant:
1. *Automatisierung erstellen → ⋮ → In YAML bearbeiten* öffnen.
2. Die Vorlage einfügen.
3. `notify.mobile_app_DEIN_HANDY` durch dein Handy ersetzen.

Titel und Text kommen schon fertig auf Deutsch, z. B. „✅ mein-projekt: fertig“. Die MQTT-Werte selbst sind englisch (`waiting` / `done`), damit Automatisierungen in jeder Sprache gleich funktionieren.

**Umbenannte Sitzungen**: Hast du eine Claude-Sitzung umbenannt (z. B. „AgrarOpen Planung“), steht dieser Name im Titel der Meldung statt des Projektnamens. So lassen sich mehrere Sitzungen desselben Projekts unterscheiden.

**Sessions auswählen**: Das Menü *Sessions* zeigt die Sitzungen der letzten 14 Tage. Ohne Haken sendet eine Sitzung nichts mehr, z. B. meldet nur „AgrarOpen Planung“ aufs Handy. Per Befehl: `claude-notify-mqtt mute "<Name>"` / `unmute`.

**Updates**: Das Taskleisten-Programm schaut beim Start und alle 6 Stunden auf GitHub nach einer neuen Version. *Updates → Installieren* lädt sie, prüft die SHA-256-Summe und startet die neue Version. Optional automatisch (nie während Claude arbeitet). In Home Assistant erscheint eine Update-Entität, über die man ebenfalls installieren kann. Per Befehl: `claude-notify-mqtt update`.

**Vom Handy antworten** (optional): Bist du *abwesend*, kommen Fragen von Claude aufs Handy. Du brauchst dafür die Home-Assistant-**Companion-App** am Handy.
- **Freigaben** (ab 0.5.0): Knöpfe **Erlauben / Ablehnen**.
- **Auswahlfragen** (ab 0.6.0): bis 3 Optionen als Knöpfe, sonst nummerierte Liste und **Antworten …**: Nummer(n) (z. B. `2` oder `1 3`) oder eigene Antwort eintippen. Mehrere Fragen kommen nacheinander.
- **„fertig – weiter?“** (ab 0.6.0): Ist Claude fertig, zeigt das Handy das Ende der Antwort mit **Weiter**, **Anweisung …** (nächsten Auftrag eintippen) und **Fertig**. Ersetzt beim Abwesend-Sein die normale Fertig-Meldung.

**Update von 0.5.x**: Automatisierung neu einfügen (Schritt 3, sie hat sich geändert) und Claude-Sitzungen neu starten. Das Taskleisten-Programm trägt die neuen Hooks beim Start selbst ein, sonst `claude-notify-mqtt install-hooks`.

Einrichten (einmalig):
1. **Einschalten**: im Menü *Vom Handy antworten → Einschalten* wählen. Ohne Taskleisten-Programm: `claude-notify-mqtt config set remote_answer=true`, dann `claude-notify-mqtt install-hooks`. Das trägt die Hooks `PermissionRequest`, `PreToolUse` und einen zweiten `Stop` ein. **Danach die Claude-Sitzungen neu starten**, laufende Sitzungen kennen die Hooks noch nicht.
2. **Optional Befehl anzeigen**: *Befehl / Dateiname mitsenden* anhaken (`send_details=true`). Ohne das zeigt das Handy nur Sitzungsname und Werkzeug (z. B. `Bash`).
3. **Automatisierung in Home Assistant**: *Vom Handy antworten → HA-Automatisierung für Antworten kopieren* (oder `claude-notify-mqtt automation answers`). In Home Assistant *Einstellungen → Automatisierungen → Automatisierung erstellen → ⋮ → In YAML bearbeiten*, alles durch die Vorlage ersetzen, `notify.mobile_app_DEIN_HANDY` an beiden Stellen durch dein Handy ersetzen (*Entwicklerwerkzeuge → Aktionen*, `notify.mobile_app` eintippen), speichern. Die Topics deines PCs sind schon eingetragen.
4. **Testen**: *Abwesend* einschalten und Claude etwas tun lassen, das eine Freigabe braucht, z. B. `git status` ausführen lassen. Am Handy *Erlauben* tippen. Danach *Abwesend* wieder aus.

Im Alltag beim Weggehen *Abwesend* einschalten: im Menü, über `switch.claude_code_<pc>_away` in Home Assistant (z. B. per Automatisierung beim Verlassen des Hauses, Beispiel oben im englischen Abschnitt) oder automatisch nach X Minuten ohne Eingabe (Windows; schaltet sich bei Rückkehr wieder aus). Ist *Abwesend* aus, ändert sich nichts: Der normale Dialog kommt sofort.

Kommt innerhalb von `answer_wait_s` (Standard 5 Minuten) keine Antwort, ist *Abwesend* aus oder der Broker nicht erreichbar, erscheint der normale Dialog am PC (bei „weiter?“ endet der Durchgang normal). Plan-Freigaben bleiben am PC. Claude Code erlaubt höchstens 8× „Weiter“ hintereinander. Jede Frage hat eine eigene Zufalls-ID. Gesendet werden Sitzungsname und Werkzeug (z. B. `Bash`), bei Auswahlfragen Frage und Optionen, bei „weiter?“ der erste Satz der Antwort. Nur mit `send_details=true` kommen der Befehl bzw. Dateiname bzw. die letzten Zeilen der Antwort (max. 400 Zeichen, ohne Code und Tabellen) dazu, mit Passwörtern, Tokens und Schlüsseln als `•••`, gekürzt auf 150 Zeichen. **Empfehlung**: den MQTT-Benutzer per Mosquitto-ACL auf seine eigenen Topics beschränken (Beispiel im englischen Abschnitt *Answer from the phone*), damit kein anderes Gerät Freigaben senden kann.

**Testen**: im Menü *Testmeldung senden* wählen oder `claude-notify-mqtt test` ausführen.

**Datenschutz**: Übertragen werden nur der Projektname, der Sitzungsname (falls umbenannt) und der erste Satz von Claudes letzter Antwort. Markdown und Code werden entfernt, Pfade auf den Dateinamen gekürzt, der Text auf höchstens 120 Zeichen begrenzt. Keine Prompts, keine Dateiinhalte, keine Pfade. Die Update-Prüfung fragt nur die GitHub-API nach der neuesten Version (abschaltbar mit `update_check=false`).

**Umstieg von „Claude-Melder“ (0.1.0)**:
- Die Einstellungen werden übernommen.
- `install-hooks` ersetzt die alten Hook-Einträge.
- Das alte Gerät in Home Assistant wird entfernt.
