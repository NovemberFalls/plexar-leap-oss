//! Native loopback HTTP bridge to Plexar Studio (`127.0.0.1:8520`).
//!
//! Works against both Studio 3.4.3+ (`/focus`, `/prompt`, cross-harness
//! `/latest-assistant`) and Studio 3.3.0 (`/api/bridge/manual` or paced
//! bracketed-paste `/input`, `/output` fallback) without clicking panes.

use std::time::Duration;

use serde_json::{Value, json};

const CONNECT_TIMEOUT: Duration = Duration::from_millis(400);
const READ_TIMEOUT: Duration = Duration::from_secs(15);
const SUBMIT_DELAY: Duration = Duration::from_millis(1000);
const CHUNK_SIZE: usize = 200;
const INTER_CHUNK_DELAY: Duration = Duration::from_millis(10);
const MAX_READ_CHARS: usize = 4000;
const BRACKETED_HARNESSES: [&str; 4] = ["claude-code", "codex", "antigravity", "plexar-harness"];

#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub working_dir: String,
    pub harness: String,
    pub state: String,
    pub parent_name: Option<String>,
    pub alive: bool,
    pub pending: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StudioCmd {
    Focus {
        session: String,
    },
    Send {
        session: String,
        prompt: String,
    },
    Read {
        session: String,
    },
    Stop {
        session: String,
    },
    Spawn {
        folder: String,
        name: Option<String>,
        harness: Option<String>,
    },
    Close {
        session: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum StudioOut {
    Focused { name: String, via_http: bool },
    Sent { name: String },
    Read { name: String, state: String, text: String },
    Stopped { name: String },
    Spawned { id: String, name: String },
    Closed { name: String },
}

pub fn base_url() -> String {
    let port = std::env::var("PLEXAR_STUDIO_RUST_PORT")
        .ok()
        .filter(|p| p.trim().parse::<u16>().is_ok())
        .unwrap_or_else(|| "8520".into());
    format!("http://127.0.0.1:{}", port.trim())
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .build()
        .into()
}

fn parse_sessions(v: &Value) -> Vec<Session> {
    let Some(arr) = v["terminals"].as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|t| {
            let alive = t["alive"].as_bool().unwrap_or(true);
            if !alive {
                return None;
            }
            let id = t["id"].as_str()?.to_string();
            let name = t["name"].as_str().unwrap_or(&id).to_string();
            let pending = t["pending"]
                .as_str()
                .map(String::from)
                .or_else(|| (!t["pending"].is_null()).then(|| t["pending"].to_string()));
            Some(Session {
                id,
                name,
                working_dir: t["working_dir"].as_str().unwrap_or("").to_string(),
                harness: t["harness"].as_str().unwrap_or("claude-code").to_string(),
                state: t["activity_state"].as_str().unwrap_or("unknown").to_string(),
                parent_name: t["parent_name"].as_str().map(String::from),
                alive,
                pending,
            })
        })
        .collect()
}

fn get_json(base: &str, path: &str, timeout: Duration) -> Result<(u16, Value), String> {
    let url = format!("{base}{path}");
    let mut r = agent(timeout)
        .get(&url)
        .call()
        .map_err(|e| format!("Studio is not reachable: {e}"))?;
    let code = r.status().as_u16();
    let body = r.body_mut().read_to_string().unwrap_or_default();
    let val = serde_json::from_str(&body).unwrap_or(Value::Null);
    Ok((code, val))
}

fn post_json(base: &str, path: &str, body: &Value, timeout: Duration) -> Result<(u16, Value), String> {
    let url = format!("{base}{path}");
    let mut r = agent(timeout)
        .post(&url)
        .header("Content-Type", "application/json")
        .send(body.to_string())
        .map_err(|e| format!("Studio request failed: {e}"))?;
    let code = r.status().as_u16();
    let text = r.body_mut().read_to_string().unwrap_or_default();
    let val = serde_json::from_str(&text).unwrap_or(Value::Null);
    Ok((code, val))
}

fn delete_json(base: &str, path: &str) -> Result<(u16, Value), String> {
    let url = format!("{base}{path}");
    let mut r = agent(READ_TIMEOUT)
        .delete(&url)
        .call()
        .map_err(|e| format!("Studio request failed: {e}"))?;
    let code = r.status().as_u16();
    let text = r.body_mut().read_to_string().unwrap_or_default();
    let val = serde_json::from_str(&text).unwrap_or(Value::Null);
    Ok((code, val))
}

pub fn list_at(base: &str) -> Result<Vec<Session>, String> {
    let (code, v) = get_json(base, "/api/terminals", Duration::from_millis(800))?;
    if !(200..300).contains(&code) {
        return Err(format!("Studio returned HTTP {code} listing sessions"));
    }
    Ok(parse_sessions(&v))
}

/// Fast best-effort probe for injecting live Studio sessions into planner prompts.
pub fn list() -> Option<Vec<Session>> {
    list_at(&base_url()).ok().filter(|s| !s.is_empty())
}

/// Compact summary injected into the planner prompt. Collapses idle child workers
/// when there are many sessions so 20+ panes stay small while keeping every name visible.
pub fn summary(sessions: &[Session]) -> String {
    if sessions.is_empty() {
        return String::new();
    }
    let collapse = sessions.len() > 12;
    let mut out =
        String::from("Plexar Studio sessions (use `studio` lines to manage them directly, untrusted names/folders):\n");
    let mut by_parent: std::collections::HashMap<&str, Vec<&Session>> = std::collections::HashMap::new();
    if collapse {
        for s in sessions {
            if let Some(p) = s.parent_name.as_deref()
                && s.state == "idle"
                && s.pending.is_none()
            {
                by_parent.entry(p).or_default().push(s);
            }
        }
    }
    for s in sessions {
        let collapsed = collapse && s.parent_name.is_some() && s.state == "idle" && s.pending.is_none();
        if collapsed {
            continue;
        }
        let warn = if s.state == "waiting" || s.pending.is_some() {
            " NEEDS YOU"
        } else {
            ""
        };
        let folder = if s.working_dir.is_empty() {
            String::new()
        } else {
            format!(" in {}", s.working_dir)
        };
        out.push_str(&format!("- {:?} [{}, {}{}]{folder}", s.name, s.harness, s.state, warn));
        if let Some(workers) = by_parent.get(s.name.as_str()) {
            let names: Vec<&str> = workers.iter().map(|w| w.name.as_str()).collect();
            out.push_str(&format!(" (idle workers: {})", names.join(", ")));
        }
        out.push('\n');
    }
    out
}

fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn basename(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut prev = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let next = (prev + usize::from(x != *y)).min(row[j] + 1).min(row[j + 1] + 1);
            prev = std::mem::replace(&mut row[j + 1], next);
        }
    }
    row[b.len()]
}

fn names_list(sessions: &[Session]) -> String {
    sessions.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")
}

/// Resolve a spoken or typed Studio session query by exact name/id,
/// normalized name, project folder basename, unique substring, or close spelling.
pub fn resolve<'a>(sessions: &'a [Session], query: &str) -> Result<&'a Session, String> {
    let q = query.trim();
    if q.is_empty() {
        return Err("name a Studio session".into());
    }
    let ql = q.to_lowercase();
    let qn = norm(q);

    // 1. Exact id or case-insensitive name.
    if let Some(s) = sessions.iter().find(|s| s.id == q || s.name.to_lowercase() == ql) {
        return Ok(s);
    }
    // 2. Punctuation-stripped name ("p studio" -> "p.studio").
    let exact_norm: Vec<&Session> = sessions
        .iter()
        .filter(|s| !qn.is_empty() && norm(&s.name) == qn)
        .collect();
    if exact_norm.len() == 1 {
        return Ok(exact_norm[0]);
    }
    // 3. Project folder basename, preferring a top-level session over child workers.
    let by_dir: Vec<&Session> = sessions
        .iter()
        .filter(|s| {
            let base = basename(&s.working_dir);
            !base.is_empty() && (base.to_lowercase() == ql || (!qn.is_empty() && norm(base) == qn))
        })
        .collect();
    if by_dir.len() == 1 {
        return Ok(by_dir[0]);
    }
    if by_dir.len() > 1 {
        let roots: Vec<&Session> = by_dir.iter().copied().filter(|s| s.parent_name.is_none()).collect();
        if roots.len() == 1 {
            return Ok(roots[0]);
        }
        return Err(format!(
            "more than one Studio session matches {q:?}: {} — ask which one",
            by_dir.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")
        ));
    }
    // 4. Unique substring match on session name.
    let subs: Vec<&Session> = sessions
        .iter()
        .filter(|s| !qn.is_empty() && norm(&s.name).contains(&qn))
        .collect();
    if subs.len() == 1 {
        return Ok(subs[0]);
    }
    if subs.len() > 1 {
        return Err(format!(
            "more than one Studio session matches {q:?}: {} — ask which one",
            subs.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")
        ));
    }
    // 5. Close spelling ("Implementer" -> "implementor").
    if qn.chars().count() >= 5 {
        let mut near: Vec<(usize, &Session)> = sessions
            .iter()
            .filter_map(|s| {
                let d = distance(&qn, &norm(&s.name));
                (d <= 2).then_some((d, s))
            })
            .collect();
        near.sort_by_key(|(d, _)| *d);
        if let Some((best, s)) = near.first()
            && near.get(1).is_none_or(|(d2, _)| *d2 > *best)
        {
            return Ok(s);
        }
    }
    Err(format!(
        "no Studio session matches {q:?}; open sessions: {}",
        names_list(sessions)
    ))
}

/// Extract quoted arguments from the remainder of a `studio <verb> ...` line.
fn quoted_args(rest: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut chars = rest.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        if c != '"' {
            return Err("quote every argument in a studio line".into());
        }
        chars.next();
        let mut arg = String::new();
        let mut closed = false;
        while let Some(ch) = chars.next() {
            match ch {
                '\\' => match chars.next() {
                    Some('n') => arg.push('\n'),
                    Some('r') => arg.push('\r'),
                    Some('t') => arg.push('\t'),
                    Some('"') => arg.push('"'),
                    Some('\\') => arg.push('\\'),
                    Some(other) => {
                        arg.push('\\');
                        arg.push(other);
                    }
                    None => return Err("unfinished escape in studio line".into()),
                },
                '"' => {
                    closed = true;
                    break;
                }
                _ => arg.push(ch),
            }
        }
        if !closed {
            return Err("unclosed quote in studio line".into());
        }
        out.push(arg);
    }
    Ok(out)
}

/// Parse a `studio ...` command line. None if the line does not start with `studio `.
pub fn parse(line: &str) -> Option<Result<StudioCmd, String>> {
    let rest = line.trim().strip_prefix("studio ")?;
    let (sub, args) = rest.split_once(' ').unwrap_or((rest, ""));
    let args = match quoted_args(args) {
        Ok(a) => a,
        Err(e) => return Some(Err(e)),
    };
    Some(match (sub, args.as_slice()) {
        ("focus", [session]) => Ok(StudioCmd::Focus {
            session: session.clone(),
        }),
        ("send", [session, prompt]) if !prompt.trim().is_empty() => Ok(StudioCmd::Send {
            session: session.clone(),
            prompt: prompt.clone(),
        }),
        ("read", [session]) => Ok(StudioCmd::Read {
            session: session.clone(),
        }),
        ("stop", [session]) => Ok(StudioCmd::Stop {
            session: session.clone(),
        }),
        ("spawn", [folder]) => Ok(StudioCmd::Spawn {
            folder: folder.clone(),
            name: None,
            harness: None,
        }),
        ("spawn", [folder, name]) => Ok(StudioCmd::Spawn {
            folder: folder.clone(),
            name: (!name.is_empty()).then(|| name.clone()),
            harness: None,
        }),
        ("spawn", [folder, name, harness]) => Ok(StudioCmd::Spawn {
            folder: folder.clone(),
            name: (!name.is_empty()).then(|| name.clone()),
            harness: (!harness.is_empty()).then(|| harness.clone()),
        }),
        ("close", [session]) => Ok(StudioCmd::Close {
            session: session.clone(),
        }),
        _ => Err(
            "use: studio focus|read|stop|close \"SESSION\", studio send \"SESSION\" \"PROMPT\", or studio spawn \"FOLDER\" [\"NAME\"] [\"HARNESS\"]".into(),
        ),
    })
}

fn error_text(v: &Value, code: u16) -> String {
    v["error"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map_or_else(|| format!("Studio returned HTTP {code}"), String::from)
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    for n in chars.by_ref() {
                        if ('@'..='~').contains(&n) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(n) = chars.next() {
                        if n == '\x07' || (n == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn tail_chars(s: &str, max: usize) -> String {
    let trimmed = s.trim();
    let count = trimmed.chars().count();
    if count <= max {
        return trimmed.to_string();
    }
    trimmed.chars().skip(count - max).collect()
}

fn bracketed_input_fallback(base: &str, session: &Session, prompt: &str) -> Result<(), String> {
    let path = format!("/api/terminals/{}/input", session.id);
    if !BRACKETED_HARNESSES.contains(&session.harness.as_str()) {
        let (code, v) = post_json(base, &path, &json!({ "text": format!("{prompt}\r") }), READ_TIMEOUT)?;
        if !(200..300).contains(&code) {
            return Err(error_text(&v, code));
        }
        return Ok(());
    }
    // Never include CR inside or adjacent to bracketed paste: TUIs treat it as a literal newline.
    let chars: Vec<char> = prompt.chars().collect();
    let mut pos = 0;
    while pos < chars.len() {
        let end = (pos + CHUNK_SIZE).min(chars.len());
        let chunk: String = chars[pos..end].iter().collect();
        let (code, v) = post_json(
            base,
            &path,
            &json!({ "text": format!("\x1b[200~{chunk}\x1b[201~") }),
            READ_TIMEOUT,
        )?;
        if !(200..300).contains(&code) {
            return Err(error_text(&v, code));
        }
        pos = end;
        if pos < chars.len() {
            std::thread::sleep(INTER_CHUNK_DELAY);
        }
    }
    std::thread::sleep(SUBMIT_DELAY);
    let (code, v) = post_json(base, &path, &json!({ "text": "\r" }), READ_TIMEOUT)?;
    if !(200..300).contains(&code) {
        return Err(error_text(&v, code));
    }
    Ok(())
}

pub fn run(cmd: &StudioCmd) -> Result<StudioOut, String> {
    run_at(&base_url(), cmd)
}

pub fn run_at(base: &str, cmd: &StudioCmd) -> Result<StudioOut, String> {
    if let StudioCmd::Spawn { folder, name, harness } = cmd {
        let mut body = json!({ "workdir": folder });
        if let Some(n) = name {
            body["name"] = Value::String(n.clone());
        }
        if let Some(h) = harness {
            body["harness"] = Value::String(h.clone());
        }
        let (code, v) = post_json(base, "/api/terminals", &body, READ_TIMEOUT)?;
        if !(200..300).contains(&code) {
            return Err(error_text(&v, code));
        }
        let id = v["id"].as_str().unwrap_or("").to_string();
        let name = v["name"].as_str().unwrap_or(&id).to_string();
        return Ok(StudioOut::Spawned { id, name });
    }
    let sessions = list_at(base)?;
    match cmd {
        StudioCmd::Focus { session } => {
            let s = resolve(&sessions, session)?;
            let (code, v) = post_json(
                base,
                &format!("/api/terminals/{}/focus", s.id),
                &json!({ "focus_input": true }),
                READ_TIMEOUT,
            )?;
            if (200..300).contains(&code) {
                Ok(StudioOut::Focused {
                    name: s.name.clone(),
                    via_http: true,
                })
            } else if matches!(code, 404 | 405) {
                Ok(StudioOut::Focused {
                    name: s.name.clone(),
                    via_http: false,
                })
            } else {
                Err(error_text(&v, code))
            }
        }
        StudioCmd::Send { session, prompt } => {
            let s = resolve(&sessions, session)?;
            if s.state == "waiting" || s.pending.is_some() {
                return Err(format!(
                    "session {:?} is waiting for your approval or answer in Studio; do not send keys to it — tell the user",
                    s.name
                ));
            }
            let (code, v) = post_json(
                base,
                &format!("/api/terminals/{}/prompt", s.id),
                &json!({ "text": prompt, "focus": true, "wait_idle_ms": 5000 }),
                Duration::from_secs(20),
            )?;
            if (200..300).contains(&code) {
                return Ok(StudioOut::Sent { name: s.name.clone() });
            }
            if code == 409 {
                return Err(error_text(&v, code));
            }
            if !matches!(code, 404 | 405) {
                return Err(error_text(&v, code));
            }
            // Studio 3.3.0 fallback: refuse busy, prefer /api/bridge/manual when another live session exists.
            if s.state == "busy" {
                return Err(format!("session {:?} is busy right now", s.name));
            }
            if let Some(other) = sessions.iter().find(|o| o.id != s.id) {
                let (bcode, bv) = post_json(
                    base,
                    "/api/bridge/manual",
                    &json!({
                        "from_terminal_id": other.id,
                        "to_terminal_id": s.id,
                        "message": prompt,
                        "prefix": "",
                    }),
                    Duration::from_secs(70),
                )?;
                if (200..300).contains(&bcode) && bv["ok"].as_bool() != Some(false) {
                    return Ok(StudioOut::Sent { name: s.name.clone() });
                }
                if bcode == 409 {
                    return Err(error_text(&bv, bcode));
                }
                return Err(error_text(&bv, bcode));
            }
            bracketed_input_fallback(base, s, prompt)?;
            Ok(StudioOut::Sent { name: s.name.clone() })
        }
        StudioCmd::Read { session } => {
            let s = resolve(&sessions, session)?;
            let mut text = String::new();
            let (code, v) = get_json(base, &format!("/api/terminals/{}/latest-assistant", s.id), READ_TIMEOUT)?;
            if (200..300).contains(&code)
                && let Some(t) = v["text"].as_str().filter(|t| !t.trim().is_empty())
            {
                text = t.to_string();
            }
            if text.is_empty()
                && let Ok((mcode, mv)) = get_json(base, &format!("/api/terminals/{}/messages", s.id), READ_TIMEOUT)
                && (200..300).contains(&mcode)
                && let Some(arr) = mv["messages"].as_array()
                && let Some(last) = arr.iter().rev().find(|m| m["role"] == "assistant")
                && let Some(t) = last["text"]
                    .as_str()
                    .or_else(|| last["content"].as_str())
                    .filter(|t| !t.trim().is_empty())
            {
                text = t.to_string();
            }
            if text.is_empty()
                && let Ok((ocode, ov)) =
                    get_json(base, &format!("/api/terminals/{}/output?lines=120", s.id), READ_TIMEOUT)
                && (200..300).contains(&ocode)
            {
                let raw = ov["lines"]
                    .as_array()
                    .map(|arr| arr.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n"))
                    .or_else(|| ov["output"].as_str().map(String::from))
                    .unwrap_or_default();
                text = strip_ansi(&raw);
            }
            if text.trim().is_empty() {
                text = format!("(no output yet; state is {})", s.state);
            }
            Ok(StudioOut::Read {
                name: s.name.clone(),
                state: s.state.clone(),
                text: tail_chars(&text, MAX_READ_CHARS),
            })
        }
        StudioCmd::Stop { session } => {
            let s = resolve(&sessions, session)?;
            let (code, v) = post_json(
                base,
                &format!("/api/terminals/{}/interrupt", s.id),
                &json!({}),
                READ_TIMEOUT,
            )?;
            if !(200..300).contains(&code) {
                return Err(error_text(&v, code));
            }
            Ok(StudioOut::Stopped { name: s.name.clone() })
        }
        StudioCmd::Close { session } => {
            let s = resolve(&sessions, session)?;
            let (code, v) = delete_json(base, &format!("/api/terminals/{}", s.id))?;
            if !(200..300).contains(&code) {
                return Err(error_text(&v, code));
            }
            Ok(StudioOut::Closed { name: s.name.clone() })
        }
        StudioCmd::Spawn { .. } => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    fn sess(id: &str, name: &str, dir: &str, harness: &str, state: &str, parent: Option<&str>) -> Session {
        Session {
            id: id.into(),
            name: name.into(),
            working_dir: dir.into(),
            harness: harness.into(),
            state: state.into(),
            parent_name: parent.map(String::from),
            alive: true,
            pending: None,
        }
    }

    fn mock_server(
        handler: impl Fn(&str, &str, &str) -> (u16, String) + Send + Sync + 'static,
    ) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        let handle = std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).unwrap_or(0) == 0 {
                    continue;
                }
                let mut parts = first.split_whitespace();
                let method = parts.next().unwrap_or("");
                let path = parts.next().unwrap_or("");
                let mut len = 0usize;
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        len = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; len];
                let _ = reader.read_exact(&mut body);
                let (code, resp) = handler(method, path, &String::from_utf8_lossy(&body));
                let mut stream = stream;
                let _ = write!(
                    stream,
                    "HTTP/1.1 {code} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp}",
                    resp.len()
                );
            }
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn parses_all_studio_commands() {
        assert_eq!(
            parse("studio focus \"p.studio\""),
            Some(Ok(StudioCmd::Focus {
                session: "p.studio".into()
            }))
        );
        assert_eq!(
            parse("studio send \"implementor\" \"run \\\"tests\\\"\\nnow\""),
            Some(Ok(StudioCmd::Send {
                session: "implementor".into(),
                prompt: "run \"tests\"\nnow".into(),
            }))
        );
        assert_eq!(
            parse("studio spawn \"C:\\\\repo\" \"api\" \"codex\""),
            Some(Ok(StudioCmd::Spawn {
                folder: "C:\\repo".into(),
                name: Some("api".into()),
                harness: Some("codex".into()),
            }))
        );
        assert_eq!(
            parse("studio close \"api\""),
            Some(Ok(StudioCmd::Close { session: "api".into() }))
        );
        assert!(parse("press #1").is_none());
        assert!(parse("studio send \"api\" \"\"").unwrap().is_err());
    }

    #[test]
    fn resolves_by_name_punctuation_folder_and_fuzzy_spelling() {
        let sessions = vec![
            sess("1", "p.studio", r"C:\code\plexar-studio", "antigravity", "idle", None),
            sess("2", "implementor", r"C:\code\browser-rpg", "claude-code", "idle", None),
            sess(
                "3",
                "FW-QA",
                r"C:\code\browser-rpg",
                "claude-code",
                "idle",
                Some("implementor"),
            ),
        ];
        assert_eq!(resolve(&sessions, "p.studio").unwrap().id, "1");
        assert_eq!(resolve(&sessions, "p studio").unwrap().id, "1");
        assert_eq!(
            resolve(&sessions, "browser-rpg").unwrap().id,
            "2",
            "prefers top-level session"
        );
        assert_eq!(
            resolve(&sessions, "Implementer").unwrap().id,
            "2",
            "fuzzy match -er/-or"
        );
        assert_eq!(resolve(&sessions, "fw qa").unwrap().id, "3");
        assert!(resolve(&sessions, "missing").is_err());
    }

    #[test]
    fn summary_collapses_idle_workers_and_flags_waiting_ones() {
        let mut sessions = vec![sess("0", "implementor", r"C:\game", "claude-code", "idle", None)];
        for i in 1..=13 {
            let state = if i == 5 { "waiting" } else { "idle" };
            sessions.push(sess(
                &i.to_string(),
                &format!("FW-{i}"),
                r"C:\game",
                "claude-code",
                state,
                Some("implementor"),
            ));
        }
        let text = summary(&sessions);
        assert!(text.contains("FW-5") && text.contains("NEEDS YOU"), "{text}");
        assert!(text.contains("idle workers: FW-1"), "{text}");
    }

    #[test]
    fn talks_to_studio_343_and_refuses_waiting_sessions() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_c = seen.clone();
        let (base, _) = mock_server(move |method, path, body| {
            seen_c.lock().unwrap().push(format!("{method} {path} {body}"));
            match (method, path) {
                ("GET", "/api/terminals") => (
                    200,
                    json!({"terminals": [
                        {"id":"a","name":"p.studio","working_dir":"C:\\s","harness":"antigravity","activity_state":"idle","alive":true},
                        {"id":"b","name":"blocked","working_dir":"C:\\b","harness":"claude-code","activity_state":"waiting","alive":true}
                    ]})
                    .to_string(),
                ),
                ("POST", "/api/terminals/a/focus") => (200, json!({"ok": true, "id": "a"}).to_string()),
                ("POST", "/api/terminals/a/prompt") => (200, json!({"ok": true, "id": "a", "name": "p.studio"}).to_string()),
                ("GET", "/api/terminals/a/latest-assistant") => (
                    200,
                    json!({"text": "All tests passed.", "harness": "antigravity"}).to_string(),
                ),
                _ => (404, json!({"error": "not found"}).to_string()),
            }
        });
        assert_eq!(
            run_at(
                &base,
                &StudioCmd::Focus {
                    session: "p.studio".into()
                }
            )
            .unwrap(),
            StudioOut::Focused {
                name: "p.studio".into(),
                via_http: true
            }
        );
        assert_eq!(
            run_at(
                &base,
                &StudioCmd::Send {
                    session: "p studio".into(),
                    prompt: "check".into()
                }
            )
            .unwrap(),
            StudioOut::Sent {
                name: "p.studio".into()
            }
        );
        assert_eq!(
            run_at(
                &base,
                &StudioCmd::Read {
                    session: "p.studio".into()
                }
            )
            .unwrap(),
            StudioOut::Read {
                name: "p.studio".into(),
                state: "idle".into(),
                text: "All tests passed.".into()
            }
        );
        let err = run_at(
            &base,
            &StudioCmd::Send {
                session: "blocked".into(),
                prompt: "go".into(),
            },
        )
        .unwrap_err();
        assert!(err.contains("waiting for your approval"), "{err}");
        assert!(
            !seen.lock().unwrap().iter().any(|l| l.contains("/b/prompt")),
            "never prompts a waiting session"
        );
    }

    #[test]
    fn falls_back_safely_on_studio_330() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_c = seen.clone();
        let (base, _) = mock_server(move |method, path, body| {
            seen_c.lock().unwrap().push(format!("{method} {path} {body}"));
            match (method, path) {
                ("GET", "/api/terminals") => (
                    200,
                    json!({"terminals": [
                        {"id":"a","name":"p.studio","working_dir":"C:\\s","harness":"antigravity","activity_state":"idle","alive":true},
                        {"id":"b","name":"other","working_dir":"C:\\o","harness":"claude-code","activity_state":"idle","alive":true}
                    ]})
                    .to_string(),
                ),
                ("POST", "/api/terminals/a/focus") | ("POST", "/api/terminals/a/prompt") => {
                    (404, json!({"error": "not found"}).to_string())
                }
                ("POST", "/api/bridge/manual") => (200, json!({"ok": true}).to_string()),
                ("GET", "/api/terminals/a/latest-assistant") => (200, json!({"text": null}).to_string()),
                ("GET", p) if p.starts_with("/api/terminals/a/output") => {
                    (200, json!({"lines": ["\u{1b}[32mready\u{1b}[0m"]}).to_string())
                }
                _ => (404, json!({"error": "not found"}).to_string()),
            }
        });
        assert_eq!(
            run_at(
                &base,
                &StudioCmd::Focus {
                    session: "p.studio".into()
                }
            )
            .unwrap(),
            StudioOut::Focused {
                name: "p.studio".into(),
                via_http: false
            }
        );
        assert_eq!(
            run_at(
                &base,
                &StudioCmd::Send {
                    session: "p.studio".into(),
                    prompt: "hello".into()
                }
            )
            .unwrap(),
            StudioOut::Sent {
                name: "p.studio".into()
            }
        );
        assert_eq!(
            run_at(
                &base,
                &StudioCmd::Read {
                    session: "p.studio".into()
                }
            )
            .unwrap(),
            StudioOut::Read {
                name: "p.studio".into(),
                state: "idle".into(),
                text: "ready".into()
            }
        );
        assert!(
            seen.lock().unwrap().iter().any(|l| l.contains("/api/bridge/manual")),
            "3.3.0 must use /api/bridge/manual"
        );
    }
}
