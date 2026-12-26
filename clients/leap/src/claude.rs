//! Plans with the user's own Claude subscription, through the unmodified
//! Claude Code CLI they installed and signed in to. Leap never sees the
//! sign-in. One process stays up for the session: a turn then costs about half
//! a second instead of a CLI start.

use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use serde_json::{Value, json};

use crate::planner::{JsonLines, OnText, Planner, TURN_TIMEOUT, empty_dir, find_exe, quiet, system};

/// Variables that would move the CLI from the subscription to a billed key or
/// to another server.
pub const BILLED_ENV: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
];
/// Screenshots pile up in the conversation; start a new one after this many.
const MAX_TURNS: u32 = 24;

pub struct Claude {
    model: String,
    cli: Option<JsonLines>,
    turns: u32,
}

/// What one message from the CLI means for the turn.
#[derive(Debug, PartialEq)]
enum Step {
    Text(String),
    Done,
    Fail(String),
    Skip,
}

/// The installer's folder, then npm's.
pub fn exe() -> Result<PathBuf, String> {
    let dir = |var: &str, rest: &str| PathBuf::from(std::env::var(var).unwrap_or_default()).join(rest);
    find_exe(
        "claude",
        &[
            dir("USERPROFILE", ".local/bin"),
            dir("APPDATA", "npm/node_modules/@anthropic-ai/claude-code/bin"),
        ],
    )
    .ok_or_else(|| {
        "Claude Code is not installed. Get it at https://claude.com/claude-code, open a terminal, run claude and sign in, then press Save again".into()
    })
}

/// `claude auth status` prints JSON. A version without that command is let through: the first turn tells.
fn signed_out(status: &[u8]) -> bool {
    serde_json::from_slice::<Value>(status).is_ok_and(|v| v["loggedIn"] == false)
}

fn step(m: &Value) -> Step {
    match m["type"].as_str() {
        Some("system") if m["subtype"] == "init" => match m["apiKeySource"].as_str().unwrap_or("unknown") {
            "none" => Step::Skip,
            source => Step::Fail(format!(
                "Claude Code did not report a subscription sign-in (key source: {source}), so Leap stopped. Sign in with your subscription: claude auth login"
            )),
        },
        Some("rate_limit_event") => {
            let info = &m["rate_limit_info"];
            if info["isUsingOverage"] == true {
                Step::Fail("your Claude plan is used up and would now bill extra usage, so Leap stopped".into())
            } else if info["status"] == "rejected" {
                Step::Fail("your Claude plan's limit is reached; try later or pick another planner".into())
            } else {
                Step::Skip
            }
        }
        Some("stream_event") if m["event"]["delta"]["type"] == "text_delta" => {
            Step::Text(m["event"]["delta"]["text"].as_str().unwrap_or_default().into())
        }
        Some("result") if m["is_error"] == true => {
            Step::Fail(format!("Claude: {}", m["result"].as_str().unwrap_or("the turn failed")))
        }
        Some("result") => Step::Done,
        _ => Step::Skip,
    }
}

impl Claude {
    pub fn new(model: &str) -> Claude {
        Claude {
            model: model.into(),
            cli: None,
            turns: 0,
        }
    }

    fn start(&self) -> Result<JsonLines, String> {
        let mut cmd = Command::new(exe()?);
        cmd.args(["-p", "--model", &self.model])
            .args(["--input-format", "stream-json", "--output-format", "stream-json"])
            .args(["--include-partial-messages", "--verbose", "--no-session-persistence"])
            // No tools, no MCP servers, no settings: it can only write text.
            .args(["--tools", "", "--strict-mcp-config", "--setting-sources", ""])
            .args(["--system-prompt", &system()])
            .current_dir(empty_dir()?);
        if !self.model.contains("haiku") {
            cmd.args(["--effort", "low"]);
        }
        for k in BILLED_ENV {
            cmd.env_remove(k);
        }
        JsonLines::spawn(&mut cmd)
    }
}

impl Planner for Claude {
    fn name(&self) -> String {
        format!("claude:{}", self.model)
    }

    fn recipient(&self) -> Option<String> {
        Some("Anthropic".into())
    }

    fn warm(&mut self) -> Result<(), String> {
        if self.cli.is_none() {
            self.cli = Some(self.start()?);
            self.turns = 0;
        }
        Ok(())
    }

    fn check(&mut self) -> Result<(), String> {
        let mut cmd = Command::new(exe()?);
        cmd.args(["auth", "status"]).current_dir(empty_dir()?);
        for k in BILLED_ENV {
            cmd.env_remove(k);
        }
        let out = quiet(&mut cmd).output().map_err(|e| format!("Claude Code: {e}"))?;
        if signed_out(&out.stdout) {
            return Err(
                "Claude Code is not signed in. Open a terminal, run claude auth login, then press Save again".into(),
            );
        }
        self.warm()
    }

    fn new_task(&mut self) {
        if self.turns >= MAX_TURNS {
            self.cli = None;
        }
    }

    fn plan(&mut self, jpeg: &[u8], text: &str, on_text: OnText) -> Result<(), String> {
        self.warm()?;
        self.turns += 1;
        // Out of `self` while the turn runs: any early return drops (kills) it.
        let mut cli = self.cli.take().ok_or("no planner")?;
        cli.send(&json!({"type": "user", "message": {"role": "user", "content": [
            {"type": "image", "source": {
                "type": "base64", "media_type": "image/jpeg", "data": BASE64_STANDARD.encode(jpeg)}},
            {"type": "text", "text": text},
        ]}}))?;
        let deadline = Instant::now() + TURN_TIMEOUT;
        while let Some(m) = cli.next(deadline, on_text)? {
            match step(&m) {
                Step::Text(t) => {
                    if !on_text(&t) {
                        return Ok(());
                    }
                }
                Step::Done => {
                    self.cli = Some(cli);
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
    fn setup_tells_when_nobody_is_signed_in() {
        assert!(signed_out(br#"{"loggedIn": false, "authMethod": "none"}"#));
        assert!(!signed_out(br#"{"loggedIn": true, "authMethod": "claude.ai"}"#));
        assert!(!signed_out(b"error: unknown command 'auth'") && !signed_out(b""));
    }

    #[test]
    fn a_billed_source_or_overage_stops_the_turn() {
        let init = |s: &str| json!({"type": "system", "subtype": "init", "apiKeySource": s});
        assert_eq!(step(&init("none")), Step::Skip);
        assert!(matches!(
            step(&json!({"type": "system", "subtype": "init"})),
            Step::Fail(_)
        ));
        assert!(matches!(step(&init("ANTHROPIC_API_KEY")), Step::Fail(_)));
        let limit = |over: bool, status: &str| json!({"type": "rate_limit_event", "rate_limit_info": {"isUsingOverage": over, "status": status}});
        assert_eq!(step(&limit(false, "allowed")), Step::Skip);
        assert!(matches!(step(&limit(true, "allowed")), Step::Fail(_)));
        assert!(matches!(step(&limit(false, "rejected")), Step::Fail(_)));
    }

    #[test]
    fn text_streams_and_errors_are_reported() {
        let delta = json!({"type": "stream_event", "event": {"delta": {"type": "text_delta", "text": "click 1 2\n"}}});
        assert_eq!(step(&delta), Step::Text("click 1 2\n".into()));
        assert_eq!(step(&json!({"type": "result", "is_error": false})), Step::Done);
        assert_eq!(
            step(&json!({"type": "result", "is_error": true, "result": "no"})),
            Step::Fail("Claude: no".into())
        );
    }
}
