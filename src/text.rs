//! Text helpers: project name from cwd, first sentence of Claude's answer
//! (markdown/code removed, paths reduced to file names, max. 120 chars).

use std::path::Path;

pub const MAX_TEXT: usize = 120;

/// Project = name of the git repo root containing `cwd`, else the cwd folder name.
pub fn project_name(cwd: &str) -> String {
    let p = Path::new(cwd);
    let mut cur = Some(p);
    while let Some(d) = cur {
        if d.join(".git").exists() {
            if let Some(n) = d.file_name() {
                return n.to_string_lossy().into_owned();
            }
        }
        cur = d.parent();
    }
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "?".into())
}

/// First sentence of a (markdown) answer, cleaned for a push message.
pub fn first_sentence(text: &str) -> String {
    let mut in_fence = false;
    let mut line_found = None;
    for raw in text.lines() {
        let t = raw.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || t.is_empty() {
            continue;
        }
        // tables, rules, html
        if t.starts_with('|') || t.chars().all(|c| "-*_=".contains(c)) || t.starts_with('<') {
            continue;
        }
        let cleaned = clean_line(t);
        if cleaned.chars().any(|c| c.is_alphanumeric()) {
            line_found = Some(cleaned);
            break;
        }
    }
    let line = match line_found {
        Some(l) => l,
        None => return String::new(),
    };
    shorten(&cut_sentence(&line), MAX_TEXT)
}

/// Several cleaned lines of an answer (no code blocks, tables, html), up to
/// `max` chars, lines joined with "\n".
pub fn excerpt(text: &str, max: usize) -> String {
    let mut lines = Vec::new();
    let mut len = 0;
    for c in prose_lines(text) {
        len += c.chars().count() + 1;
        lines.push(c);
        if len > max {
            break;
        }
    }
    shorten(&lines.join("\n"), max)
}

/// Like `excerpt`, but keeps the end of the text (where Claude usually asks
/// how to go on). Cut lines are marked with "…".
pub fn excerpt_tail(text: &str, max: usize) -> String {
    let all = prose_lines(text);
    let mut lines = Vec::new();
    let mut len = 0;
    for c in all.iter().rev() {
        let n = c.chars().count() + 1;
        if len + n > max {
            if lines.is_empty() {
                return shorten(c, max);
            }
            break;
        }
        len += n;
        lines.push(c.clone());
    }
    let cut = lines.len() < all.len();
    lines.reverse();
    let body = lines.join("\n");
    if cut { format!("…\n{body}") } else { body }
}

/// Readable lines: no code blocks, tables, rules or html; markdown cleaned.
fn prose_lines(text: &str) -> Vec<String> {
    let mut in_fence = false;
    let mut lines = Vec::new();
    for raw in text.lines() {
        let t = raw.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || t.is_empty() || t.starts_with('|') || t.chars().all(|c| "-*_=".contains(c)) || t.starts_with('<') {
            continue;
        }
        let c = clean_line(t);
        if !c.chars().any(|ch| ch.is_alphanumeric()) {
            continue;
        }
        lines.push(c);
    }
    lines
}

/// Plain one-line text (e.g. a notification message), cleaned the same way.
pub fn clean_message(text: &str) -> String {
    let joined: Vec<String> = text
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .map(clean_line)
        .collect();
    shorten(&joined.join(" "), MAX_TEXT)
}

fn clean_line(t: &str) -> String {
    let mut s = t.trim_start_matches('#').trim_start();
    while let Some(r) = s.strip_prefix('>') {
        s = r.trim_start();
    }
    for p in ["- [ ] ", "- [x] ", "- ", "* ", "+ "] {
        if let Some(r) = s.strip_prefix(p) {
            s = r;
            break;
        }
    }
    // "1. " / "12) "
    let digits = s.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits < 4 {
        let rest = &s[digits..];
        if let Some(r) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            s = r;
        }
    }
    let s = strip_links(s);
    let s = s.replace("**", "").replace("__", "").replace('`', "");
    let words: Vec<String> = s.split_whitespace().map(scrub_token).collect();
    words.join(" ")
}

/// `[text](url)` -> `text`, `![alt](url)` -> `alt`.
fn strip_links(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('[') {
        let (before, after) = rest.split_at(i);
        out.push_str(before.strip_suffix('!').unwrap_or(before));
        if let Some(j) = after.find("](") {
            if let Some(k) = after[j..].find(')') {
                out.push_str(&after[1..j]);
                rest = &after[j + k + 1..];
                continue;
            }
        }
        out.push('[');
        rest = &after[1..];
    }
    out.push_str(rest);
    out
}

/// Paths -> last component, URLs -> "(Link)", single `*`/`_` emphasis removed.
fn scrub_token(w: &str) -> String {
    let lead: String = w.chars().take_while(|c| "(\"'*_".contains(*c)).collect();
    let trail_len = w
        .chars()
        .rev()
        .take_while(|c| ".,;:!?)\"'*_".contains(*c))
        .count();
    let core: String = w
        .chars()
        .skip(lead.chars().count())
        .take(w.chars().count().saturating_sub(lead.chars().count() + trail_len))
        .collect();
    let trail: String = w.chars().skip(w.chars().count() - trail_len).collect();
    let lead = lead.replace(['*', '_'], "");
    let trail = trail.replace(['*', '_'], "");
    let lower = core.to_ascii_lowercase();
    let core = if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("file:") {
        "(Link)".to_string()
    } else if looks_like_path(&core) {
        let last = core
            .trim_end_matches(['\\', '/'])
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or("")
            .to_string();
        if last.is_empty() { "…".into() } else { last }
    } else {
        core
    };
    format!("{lead}{core}{trail}")
}

/// One word with a path reduced to its file name (and a URL to "(Link)").
pub fn scrub_path(w: &str) -> String {
    scrub_token(w)
}

fn looks_like_path(s: &str) -> bool {
    if s.contains('\\') {
        return true;
    }
    let b = s.as_bytes();
    if b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\') {
        return true;
    }
    if s.starts_with('/') || s.starts_with("~/") || s.starts_with("./") || s.starts_with("../") {
        return s.len() > 1;
    }
    // a/b/c (but not "ein/aus")
    s.matches('/').count() >= 2
}

fn cut_sentence(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    for i in 0..chars.len() {
        let c = chars[i];
        if c == '.' || c == '!' || c == '?' {
            let next = chars.get(i + 1);
            if next.is_none() || next.is_some_and(|n| n.is_whitespace()) {
                // keep "z. B." / "1." style abbreviations together a bit: need >= 12 chars
                if i >= 12 || next.is_none() {
                    return chars[..=i].iter().collect();
                }
            }
        }
    }
    s.to_string()
}

pub fn shorten(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max - 1).collect();
    let cut = match cut.rfind(' ') {
        Some(i) if i > max / 2 => cut[..i].to_string(),
        _ => cut,
    };
    format!("{}…", cut.trim_end_matches([',', ';', ':', ' ', '-', '–']))
}

/// Session name the user gave in Claude Code ("Rename session"): the newest
/// `{"type":"custom-title","customTitle":…}` line of the transcript.
/// Reads only from `offset` on (bytes already scanned) and returns the new
/// offset (end of the last complete line), so big transcripts are read once.
pub fn scan_custom_title(path: &str, offset: u64) -> (Option<String>, u64) {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else { return (None, offset) };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = if offset > len { 0 } else { offset }; // file replaced/shortened
    if f.seek(SeekFrom::Start(start)).is_err() {
        return (None, offset);
    }
    let mut buf = Vec::new();
    if f.take(len - start).read_to_end(&mut buf).is_err() {
        return (None, offset);
    }
    // only complete lines; a half-written last line is read next time
    let end = match buf.iter().rposition(|b| *b == b'\n') {
        Some(i) => i + 1,
        None => return (None, start),
    };
    let mut title = None;
    for line in buf[..end].split(|b| *b == b'\n') {
        // cheap pre-check before parsing JSON
        if line.len() > 4096 || !line.windows(12).any(|w| w == b"custom-title") {
            continue;
        }
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(line) {
            if v.get("type").and_then(|t| t.as_str()) == Some("custom-title") {
                if let Some(t) = v.get("customTitle").and_then(|t| t.as_str()) {
                    title = Some(t.trim().to_string());
                }
            }
        }
    }
    (title, start + end as u64)
}

/// Last assistant text from a Claude Code transcript (JSONL). Reads only the tail.
pub fn last_assistant_text(path: &str) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(4 * 1024 * 1024);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.lines().collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0); // partial line
    }
    // newest assistant line with text; collect text of the same message id
    let mut msg_id: Option<String> = None;
    let mut parts: Vec<String> = Vec::new();
    for l in lines.iter().rev() {
        let v: serde_json::Value = match serde_json::from_str(l) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if v.get("type").and_then(|t| t.as_str()) != Some("assistant") {
            if msg_id.is_some() && v.get("type").and_then(|t| t.as_str()) == Some("user") {
                break;
            }
            continue;
        }
        let m = &v["message"];
        let id = m.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string();
        if let Some(cur) = &msg_id {
            if *cur != id {
                break;
            }
        }
        let mut txt = String::new();
        if let Some(arr) = m.get("content").and_then(|c| c.as_array()) {
            for c in arr {
                if c.get("type").and_then(|t| t.as_str()) == Some("text") {
                    if let Some(t) = c.get("text").and_then(|t| t.as_str()) {
                        txt.push_str(t);
                        txt.push('\n');
                    }
                }
            }
        }
        if txt.trim().is_empty() {
            if msg_id.is_none() {
                continue;
            }
        } else {
            if msg_id.is_none() {
                msg_id = Some(id);
            }
            parts.push(txt);
        }
    }
    if parts.is_empty() {
        return None;
    }
    parts.reverse();
    Some(parts.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excerpt_keeps_end() {
        let t = "Zeile eins ist lang genug.\n\n```\ngeheim\n```\n| a | b |\nZeile zwei.\nSoll ich weitermachen?";
        assert_eq!(excerpt_tail(t, 400), "Zeile eins ist lang genug.\nZeile zwei.\nSoll ich weitermachen?");
        assert_eq!(excerpt_tail(t, 40), "…\nZeile zwei.\nSoll ich weitermachen?");
        assert!(!excerpt(t, 400).contains("geheim"));
    }

    #[test]
    fn sentence_basic() {
        assert_eq!(
            first_sentence("## Fertig\n\nDer Build ist durch. Danach habe ich getestet."),
            "Fertig"
        );
        assert_eq!(
            first_sentence("Der Build ist durch. Danach habe ich getestet."),
            "Der Build ist durch."
        );
        assert_eq!(
            first_sentence("**Erledigt** – Version 0.2.0 ist gebaut! Weiter"),
            "Erledigt – Version 0.2.0 ist gebaut!"
        );
    }

    #[test]
    fn code_and_paths() {
        let t = "```rust\nfn main() {}\n```\nGeändert: `C:\\Users\\me\\Documents\\GitHub\\x\\src\\main.rs` und [README](https://x.y/z).";
        assert_eq!(first_sentence(t), "Geändert: main.rs und README.");
        assert_eq!(
            first_sentence("Siehe /home/u/projekt/datei.txt sowie https://example.com/a für mehr."),
            "Siehe datei.txt sowie (Link) für mehr."
        );
        assert_eq!(first_sentence("Schalter ein/aus geht."), "Schalter ein/aus geht.");
    }

    #[test]
    fn list_and_length() {
        assert_eq!(first_sentence("- erster Punkt\n- zweiter"), "erster Punkt");
        let long = "Wort ".repeat(60);
        let s = first_sentence(&long);
        assert!(s.chars().count() <= MAX_TEXT, "{}", s.chars().count());
        assert!(s.ends_with('…'));
    }

    #[test]
    fn message_clean() {
        assert_eq!(
            clean_message("Claude needs your permission to use Bash"),
            "Claude needs your permission to use Bash"
        );
    }

    #[test]
    fn custom_title_incremental() {
        let dir = std::env::temp_dir().join("claude-notify-mqtt-test-title");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.jsonl");
        let ps = p.to_str().unwrap();
        std::fs::write(&p, "{\"type\":\"ai-title\",\"aiTitle\":\"Auto\"}\n{\"type\":\"user\"}\n").unwrap();
        let (t, off) = scan_custom_title(ps, 0);
        assert_eq!(t, None);
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        use std::io::Write;
        writeln!(f, "{{\"type\":\"custom-title\",\"customTitle\":\"AgrarOpen Planung\",\"sessionId\":\"x\"}}").unwrap();
        write!(f, "{{\"type\":\"custom-ti").unwrap(); // half-written line
        let (t, off2) = scan_custom_title(ps, off);
        assert_eq!(t.as_deref(), Some("AgrarOpen Planung"));
        writeln!(f, "tle\",\"sessionId\":\"x\",\"customTitle\":\"Neu\"}}").unwrap();
        let (t, _) = scan_custom_title(ps, off2);
        assert_eq!(t.as_deref(), Some("Neu"));
    }

    #[test]
    fn transcript_tail() {
        let dir = std::env::temp_dir().join("claude-notify-mqtt-test");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.jsonl");
        let lines = [
            r#"{"type":"user","message":{"role":"user","content":"hi"}}"#,
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"Alt."}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result"}]}}"#,
            r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"text","text":"Neu ist fertig."}]}}"#,
            r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"text","text":"Zweiter Teil."}]}}"#,
            r#"{"type":"system","subtype":"x"}"#,
        ];
        std::fs::write(&p, lines.join("\n")).unwrap();
        let t = last_assistant_text(p.to_str().unwrap()).unwrap();
        assert_eq!(first_sentence(&t), "Neu ist fertig.");
        assert!(t.contains("Zweiter Teil."));
    }
}
