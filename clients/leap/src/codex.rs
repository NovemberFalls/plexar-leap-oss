//! Plans with the user's own ChatGPT plan, through the Codex CLI they
//! installed and signed in to (`codex app-server`, JSON-RPC over stdio).
//! Codex is an agent with its own tools, so it is locked down first, and a
//! turn that starts anything but text is stopped.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use serde_json::{Value, json};

use crate::planner::{JsonLines, OnText, Planner, TURN_TIMEOUT, empty_dir, find_exe, quiet, system};

/// Turned off when this Codex has them (it refuses unknown names).
const DISABLE: &[&str] = &[
    "shell_tool",
    "unified_exec",
    "apps",
    "plugins",
    "browser_use",
    "browser_use_external",
    "computer_use",
    "in_app_browser",
    "image_generation",
    "view_image",
    "multi_agent",
    "multi_agent_v2",
    "memories",
    "hooks",
    "goals",
    "sleep_tool",
    "tool_suggest",
    "web_search_request",
    "web_search_cached",
    "standalone_web_search",
    "skill_mcp_dependency_install",
    "request_permissions_tool",
];
const TEXT_ITEMS: &[&str] = &["userMessage", "agentMessage", "reasoning", "plan", "contextCompaction"];
pub const BILLED_ENV: &[&str] = &["OPENAI_API_KEY", "CODEX_API_KEY", "OPENAI_BASE_URL"];

pub struct Codex {
    model: String,
    rpc: Option<Rpc>,
}

struct Rpc {
    io: JsonLines,
    id: u64,
    thread: Option<String>,
}

#[derive(Debug, PartialEq)]
enum Step {
    Text(String),
    Done,
    Fail(String),
    Skip,
}

fn step(m: &Value) -> Step {
    let p = &m["params"];
    // Codex asks for something (run a command, change a file): never.
    if m.get("id").is_some() && m.get("method").is_some() {
        return Step::Fail(format!("Codex asked for {}, which Leap does not allow", m["method"]));
    }
    match m["method"].as_str() {
        Some("item/started") => match p["item"]["type"].as_str() {
            Some(kind) if TEXT_ITEMS.contains(&kind) => Step::Skip,
            kind => Step::Fail(format!("Codex started {kind:?}, which Leap does not allow")),
        },
        Some("item/agentMessage/delta") => Step::Text(p["delta"].as_str().unwrap_or_default().into()),
        Some("error") if p["willRetry"] == true => Step::Skip,
        Some("error") => Step::Fail(format!("Codex: {}", p["error"]["message"].as_str().unwrap_or("error"))),
        Some("turn/completed") if p["turn"]["status"] == "failed" => Step::Fail(format!(
            "Codex: {}",
            p["turn"]["error"]["message"].as_str().unwrap_or("the turn failed")
        )),
        Some("turn/completed") => Step::Done,
        _ => Step::Skip,
    }
}

impl Rpc {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.id += 1;
        self.io
            .send(&json!({"id": self.id, "method": method, "params": params}))?;
        let deadline = Instant::now() + TURN_TIMEOUT;
        loop {
            let m = self.io.next(deadline, &mut |_| true)?.ok_or("stopped")?;
            if m.get("method").is_none() && m["id"] == self.id {
                return match m.get("error") {
                    Some(e) => Err(format!("Codex {method}: {}", e["message"].as_str().unwrap_or("failed"))),
                    None => Ok(m["result"].clone()),
                };
            }
        }
    }
}

fn output(exe: &Path, args: &[String]) -> Result<String, String> {
    let out = quiet(Command::new(exe).args(args))
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!("codex {} failed", args.join(" ")));
    }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
}

/// The locked-down command line. An error when it cannot be locked down.
fn lockdown(exe: &Path) -> Result<Vec<String>, String> {
    let features = output(exe, &["features".into(), "list".into()])?;
    let known: Vec<&str> = features.lines().filter_map(|l| l.split_whitespace().next()).collect();
    if !known.contains(&"shell_tool") {
        return Err("this Codex cannot turn its shell off, so Leap will not run it; update Codex".into());
    }
    let mut flags: Vec<String> = Vec::new();
    for f in DISABLE.iter().filter(|f| known.contains(f)) {
        flags.extend(["--disable".into(), f.to_string()]);
    }
    let list = output(
        exe,
        &[flags.clone(), vec!["mcp".into(), "list".into(), "--json".into()]].concat(),
    )?;
    let servers: Vec<Value> = serde_json::from_str(&list).map_err(|e| format!("codex mcp list: {e}"))?;
    let mut args = vec!["app-server".to_string()];
    args.extend(flags);
    args.extend(["-c".into(), "web_search=\"disabled\"".into()]);
    for s in &servers {
        let name = s["name"].as_str().unwrap_or_default();
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c)) {
            return Err(format!("cannot turn off the Codex MCP server {name:?}"));
        }
        args.extend(["-c".into(), format!("mcp_servers.{name}.enabled=false")]);
    }
    Ok(args)
}

pub fn exe() -> Option<PathBuf> {
    let npm = PathBuf::from(std::env::var("APPDATA").unwrap_or_default())
        .join("npm/node_modules/@openai/codex/node_modules/@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc/bin");
    find_exe("codex", &[npm])
}

impl Codex {
    pub fn new(model: &str) -> Codex {
        Codex {
            model: model.into(),
            rpc: None,
        }
    }

    fn start(&self) -> Result<Rpc, String> {
        let exe = exe().ok_or(
            "Codex is not installed. In a terminal, run npm i -g @openai/codex and codex login, then press Save again",
        )?;
        let mut cmd = Command::new(&exe);
        cmd.args(lockdown(&exe)?).current_dir(empty_dir()?);
        for k in BILLED_ENV {
            cmd.env_remove(k);
        }
        let mut rpc = Rpc {
            io: JsonLines::spawn(&mut cmd)?,
            id: 0,
            thread: None,
        };
        rpc.call(
            "initialize",
            json!({"clientInfo": {"name": "plexar-leap", "title": "Plexar Leap", "version": env!("CARGO_PKG_VERSION")}}),
        )?;
        rpc.io.send(&json!({"method": "initialized"}))?;
        let account = rpc.call("account/read", json!({}))?;
        if account["account"]["type"] != "chatgpt" {
            return Err(
                "Codex is not signed in with a ChatGPT plan (an API key would be billed). In a terminal, run codex login, then press Save again".into(),
            );
        }
        Ok(rpc)
    }

    fn thread(&self, rpc: &mut Rpc) -> Result<String, String> {
        if let Some(t) = &rpc.thread {
            return Ok(t.clone());
        }
        let mut p = json!({
            "baseInstructions": system(), "sandbox": "read-only", "approvalPolicy": "never", "ephemeral": true,
            "config": {"web_search": "disabled"}, "cwd": empty_dir()?,
        });
        if !self.model.is_empty() {
            p["model"] = json!(self.model);
        }
        let r = rpc.call("thread/start", p)?;
        let id = r["thread"]["id"].as_str().ok_or("Codex gave no thread id")?.to_string();
        rpc.thread = Some(id.clone());
        Ok(id)
    }
}

impl Planner for Codex {
    fn name(&self) -> String {
        format!(
            "chatgpt:{}",
            if self.model.is_empty() { "default" } else { &self.model }
        )
    }

    fn recipient(&self) -> Option<String> {
        Some("OpenAI".into())
    }

    fn warm(&mut self) -> Result<(), String> {
        if self.rpc.is_none() {
            let mut rpc = self.start()?;
            self.thread(&mut rpc)?;
            self.rpc = Some(rpc);
        }
        Ok(())
    }

    fn new_task(&mut self) {
        // `warm` already opened the first thread; replace only a used one.
        if let Some(rpc) = &mut self.rpc
            && rpc.id > 3
        {
            rpc.thread = None;
        }
    }

    fn plan(&mut self, jpeg: &[u8], text: &str, on_text: OnText) -> Result<(), String> {
        self.warm()?;
        let mut rpc = self.rpc.take().ok_or("no planner")?;
        let thread = self.thread(&mut rpc)?;
        let url = format!("data:image/jpeg;base64,{}", BASE64_STANDARD.encode(jpeg));
        rpc.id += 1;
        // Not `call`: text may stream before the reply to turn/start.
        rpc.io.send(&json!({"id": rpc.id, "method": "turn/start", "params": {
            "threadId": thread, "effort": "low",
            "input": [{"type": "image", "url": url}, {"type": "text", "text": text, "text_elements": []}],
        }}))?;
        let deadline = Instant::now() + TURN_TIMEOUT;
        while let Some(m) = rpc.io.next(deadline, on_text)? {
            if m.get("method").is_none() {
                if let Some(e) = m.get("error") {
                    return Err(format!(
                        "Codex: {}",
                        e["message"].as_str().unwrap_or("turn/start failed")
                    ));
                }
                continue;
            }
            match step(&m) {
                Step::Text(t) => {
                    if !on_text(&t) {
                        return Ok(());
                    }
                }
                Step::Done => {
                    self.rpc = Some(rpc);
                    return Ok(());
                }
                Step::Fail(e) => return Err(e),
                Step::Skip => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod planner_tests {
    use super::*;

    #[test]
    fn anything_but_text_stops_the_turn() {
        let item = |t: &str| json!({"method": "item/started", "params": {"item": {"type": t}}});
        assert_eq!(step(&item("agentMessage")), Step::Skip);
        assert!(matches!(step(&item("commandExecution")), Step::Fail(_)));
        assert!(matches!(step(&item("mcpToolCall")), Step::Fail(_)));
        let ask = json!({"id": 9, "method": "item/commandExecution/requestApproval", "params": {}});
        assert!(matches!(step(&ask), Step::Fail(_)));
        assert_eq!(
            step(&json!({"method": "turn/completed", "params": {"turn": {"status": "completed"}}})),
            Step::Done
        );
    }
}
