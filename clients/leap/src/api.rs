//! Plans over HTTP with an API key: Plexar (nothing billed), or OpenAI,
//! Anthropic or any OpenAI-compatible server, which bill the key's owner.

use std::io::{BufRead, BufReader};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use serde_json::{Value, json};

use crate::planner::{OnText, Planner, TICK, TURN_TIMEOUT, system};

const PLEXAR_URL: &str = "https://llm.plexar.tech/v1";
const OPENAI_URL: &str = "https://api.openai.com/v1";
const ANTHROPIC_URL: &str = "https://api.anthropic.com/v1";
const ANTHROPIC_VERSION: &str = "2026-10-21";
/// Earlier messages kept as text (screenshots are not sent again): when there are more than the first, only the second
/// stay. Not one by one: each cut changes the start of the request, and the server has to read all of it anew.
const KEEP_MESSAGES: [usize; 2] = [60, 20];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Plexar,
    OpenAi,
    Anthropic,
    /// Another OpenAI-compatible server.
    Other,
}

pub struct Api {
    kind: Kind,
    base: String,
    key: String,
    model: String,
    history: Vec<Value>,
    http: ureq::Agent,
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// https, or plain http to this machine: the key and the screen go there.
fn check_url(url: &str) -> Result<String, String> {
    let local = ["127.0.0.1", "localhost"].iter().any(|h| {
        url.strip_prefix("http://")
            .and_then(|r| r.strip_prefix(h))
            .is_some_and(|r| match r.strip_prefix(':') {
                Some(port) => port.split('/').next().is_some_and(|p| p.parse::<u16>().is_ok()),
                None => r.starts_with('/'),
            })
    });
    if !local && !url.starts_with("https://") {
        return Err(format!("{url}: use https:// (http:// only for this machine)"));
    }
    Ok(url.trim_end_matches('/').to_string())
}

/// What a turn said, without the controls of that screen: they are gone, and in a page such as Gmail they were most
/// of the request and made each step slower than the one before.
fn past(text: &str) -> &str {
    text.rfind("\nControls of the app in front ")
        .map_or(text, |end| &text[..end])
}

/// One server-sent-events line: its text, "" when it has none, or the error
/// or refusal it reports.
fn delta(kind: Kind, line: &str) -> Result<String, String> {
    let Some(v) = line
        .strip_prefix("data:")
        .and_then(|d| serde_json::from_str::<Value>(d.trim()).ok())
    else {
        return Ok(String::new());
    };
    if let Some(e) = v["error"]["message"].as_str() {
        return Err(e.into());
    }
    let (text, refused) = if kind == Kind::Anthropic {
        // Thinking has its own delta type, without `text`.
        (&v["delta"]["text"], v["delta"]["stop_reason"] == "refusal")
    } else {
        let c = &v["choices"][0];
        (&c["delta"]["content"], c["delta"]["refusal"].is_string())
    };
    if refused {
        return Err("the model declined this task".into());
    }
    Ok(text.as_str().unwrap_or_default().into())
}

fn key(name: &str) -> Result<String, String> {
    crate::keys::get(name).ok_or(format!(
        "no API key: add it in Leap, or set {name} and open a new terminal"
    ))
}

fn or<'a>(model: &'a str, default: &'a str) -> &'a str {
    if model.is_empty() { default } else { model }
}

impl Api {
    pub fn plexar(model: &str) -> Result<Api, String> {
        let base = env("LEAP_PLEXAR_URL").unwrap_or_else(|| PLEXAR_URL.into());
        let key = env("LEAP_PLEXAR_KEY").map_or_else(|| key("PLEXAR_API_KEY"), Ok)?;
        Self::new(Kind::Plexar, &base, key, model)
    }

    /// Server, key and model of Plexar, for an agent that uses the same.
    pub fn plexar_login() -> Result<[String; 3], String> {
        let mut api = Self::plexar("")?;
        api.check()?;
        Ok([api.base, api.key, api.model])
    }

    pub fn openai(model: &str) -> Result<Api, String> {
        Self::new(
            Kind::OpenAi,
            OPENAI_URL,
            key("OPENAI_API_KEY")?,
            or(model, "gpt-6-luna"),
        )
    }

    pub fn anthropic(model: &str) -> Result<Api, String> {
        // The short names `claude:` takes work here too.
        let model = match or(model, "haiku") {
            "haiku" => "claude-haiku-5-5",
            "sonnet" => "claude-sonnet-5-5",
            "opus" => "claude-opus-5-5",
            m => m,
        };
        Self::new(Kind::Anthropic, ANTHROPIC_URL, key("ANTHROPIC_API_KEY")?, model)
    }

    pub fn other(model: &str) -> Result<Api, String> {
        if model.is_empty() {
            return Err("name the model: api:MODEL".into());
        }
        let base = env("LEAP_API_URL").ok_or("api needs LEAP_API_URL, e.g. https://openrouter.ai/api/v1")?;
        Self::new(Kind::Other, &base, key("LEAP_API_KEY")?, model)
    }

    fn new(kind: Kind, base: &str, key: String, model: &str) -> Result<Api, String> {
        let http = ureq::Agent::config_builder()
            .max_redirects(0) // the key goes to this address only
            .http_status_as_error(false) // the body says what is wrong
            .timeout_global(Some(TURN_TIMEOUT))
            .timeout_connect(Some(Duration::from_secs(10)))
            .build()
            .into();
        Ok(Api {
            kind,
            base: check_url(base)?,
            key,
            model: model.into(),
            history: Vec::new(),
            http,
        })
    }

    fn body(&self, system: &str, jpeg: Option<&[u8]>, text: &str) -> Value {
        let mut content = vec![json!({"type": "text", "text": text})];
        let mut messages = Vec::new();
        if let Some(jpeg) = jpeg {
            messages.clone_from(&self.history);
            let image = BASE64_STANDARD.encode(jpeg);
            content.insert(0, if self.kind == Kind::Anthropic {
                json!({"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": image}})
            } else {
                json!({"type": "image_url", "image_url": {"url": format!("data:image/jpeg;base64,{image}"), "detail": "high"}})
            });
        }
        if self.kind == Kind::Anthropic {
            messages.push(json!({"role": "user", "content": content}));
            let mut body = json!({"model": self.model, "max_tokens": 4000, "stream": true, "messages": messages,
                "system": [{"type": "text", "text": system, "cache_control": {"type": "ephemeral"}}]});
            // Haiku 4.5 has no effort setting.
            if !self.model.contains("haiku-4") {
                body["output_config"] = json!({"effort": "low"});
            }
            // Thinking delays the first line. Opus cannot turn it off.
            if self.model == "claude-haiku-5-5" {
                body["thinking"] = json!({"type": "disabled"});
            } else if self.model == "claude-sonnet-5-5" {
                body["thinking"] = json!({"type": "between_tools"});
            }
            return body;
        }
        messages.insert(0, json!({"role": "system", "content": system}));
        messages.push(json!({"role": "user", "content": content}));
        let mut body = json!({"model": self.model, "stream": true, "messages": messages});
        match self.kind {
            Kind::Plexar => {
                body["max_tokens"] = json!(1500); // room for a written page
                body["temperature"] = json!(0);
                body["chat_template_kwargs"] = json!({"enable_thinking": false});
            }
            // Larger GPT-6 models refuse "none"; GPT-4 has no such setting.
            Kind::OpenAi if self.model == "gpt-6-luna" => body["reasoning_effort"] = json!("none"),
            Kind::OpenAi if !self.model.starts_with("gpt-4") => body["reasoning_effort"] = json!("low"),
            _ => {}
        }
        body
    }
}

impl Api {
    /// Send it and stream the answer. None: `on_text` gave up.
    fn stream(&self, body: Value, on_text: OnText) -> Result<Option<String>, String> {
        let (kind, http, key) = (self.kind, self.http.clone(), self.key.clone());
        let base = self.base.clone();
        let (tx, rx) = channel::<Result<String, String>>();
        std::thread::spawn(move || {
            let to = match kind {
                Kind::Anthropic => format!("{base}/messages"),
                _ => format!("{base}/chat/completions"),
            };
            let send = || {
                let req = http.post(&to).header("Content-Type", "application/json");
                let req = if kind == Kind::Anthropic {
                    req.header("x-api-key", &key)
                        .header("anthropic-version", ANTHROPIC_VERSION)
                } else {
                    req.header("Authorization", format!("Bearer {key}"))
                };
                req.send(body.to_string())
            };
            let mut sent = send();
            if away(&sent) {
                std::thread::sleep(Duration::from_millis(500));
                sent = send();
            }
            let body = match checked(&to, sent) {
                Ok(r) => r.into_body(),
                Err(e) => {
                    let _ = tx.send(Err(e));
                    return;
                }
            };
            for line in BufReader::new(body.into_reader()).lines() {
                let part = line.map_err(|e| e.to_string()).and_then(|l| delta(kind, &l));
                let last = part.is_err();
                if part.as_ref().is_ok_and(String::is_empty) {
                    continue;
                }
                if tx.send(part).is_err() || last {
                    return; // the engine gave up on this turn, or it failed
                }
            }
        });
        let deadline = Instant::now() + TURN_TIMEOUT;
        let mut reply = String::new();
        loop {
            match rx.recv_timeout(TICK) {
                Ok(t) => {
                    let t = t?;
                    reply.push_str(&t);
                    if !on_text(&t) {
                        return Ok(None);
                    }
                }
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) if !on_text("") => return Ok(None),
                Err(RecvTimeoutError::Timeout) if Instant::now() > deadline => {
                    return Err("the planner took too long".into());
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        if reply.trim().is_empty() {
            return Err("the model gave an empty reply".into());
        }
        Ok(Some(reply))
    }
}

/// The server is restarting or busy, or the network changed: worth one more try, because nothing was answered yet.
fn away(sent: &Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> bool {
    match sent {
        Ok(r) => matches!(r.status().as_u16(), 429 | 502..=504),
        Err(ureq::Error::Timeout(_)) => false, // that took long enough
        Err(_) => true,
    }
}

/// The response when it is a success, else the server's own explanation.
fn checked(
    to: &str,
    sent: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<ureq::http::Response<ureq::Body>, String> {
    let mut r = sent.map_err(|e| format!("{to}: {e}"))?;
    if r.status().is_success() {
        return Ok(r);
    }
    if r.status().as_u16() == 401 {
        return Err(format!("{to} did not accept this key"));
    }
    let why: Value = r.body_mut().read_json().unwrap_or_default();
    let why = why["error"]["message"].as_str().unwrap_or("no reason given");
    Err(format!("{to} answered {}: {why}", r.status().as_u16()))
}

impl Planner for Api {
    fn name(&self) -> String {
        let kind = match self.kind {
            Kind::Plexar => "plexar",
            Kind::OpenAi => "openai",
            Kind::Anthropic => "anthropic",
            Kind::Other => "api",
        };
        if self.model.is_empty() {
            return kind.into(); // the server's first model, asked for in `warm`
        }
        format!("{kind}:{}", self.model)
    }

    fn recipient(&self) -> Option<String> {
        Some(match self.kind {
            Kind::Plexar => format!("Plexar ({})", self.base),
            Kind::OpenAi => "OpenAI (billed to your API key)".into(),
            Kind::Anthropic => "Anthropic (billed to your API key)".into(),
            Kind::Other => format!("{} (billed to your API key)", self.base),
        })
    }

    fn grid(&self) -> bool {
        env("LEAP_COORDS").is_some_and(|v| v == "norm1000")
    }

    fn limited(&self) -> bool {
        self.kind != Kind::Plexar
    }

    fn warm(&mut self) -> Result<(), String> {
        if self.model.is_empty() { self.check() } else { Ok(()) }
    }

    /// The list of models is free, and only a good key gets it.
    fn check(&mut self) -> Result<(), String> {
        let to = format!("{}/models", self.base);
        let get = self.http.get(&to);
        let get = if self.kind == Kind::Anthropic {
            get.header("x-api-key", &self.key)
                .header("anthropic-version", ANTHROPIC_VERSION)
        } else {
            get.header("Authorization", format!("Bearer {}", self.key))
        };
        let list: Value = checked(&to, get.call())?
            .body_mut()
            .read_json()
            .map_err(|e| format!("{to}: {e}"))?;
        if self.model.is_empty() {
            self.model = list["data"][0]["id"]
                .as_str()
                .ok_or("the server lists no model")?
                .into();
        }
        Ok(())
    }

    fn new_task(&mut self) {
        self.history.clear();
    }

    fn plan(&mut self, jpeg: &[u8], text: &str, on_text: OnText) -> Result<(), String> {
        self.warm()?;
        let body = self.body(&system(), Some(jpeg), text);
        let Some(reply) = self.stream(body, on_text)? else {
            return Ok(());
        };
        self.history.push(json!({"role": "user", "content": past(text)}));
        self.history.push(json!({"role": "assistant", "content": reply}));
        if self.history.len() > KEEP_MESSAGES[0] {
            self.history.drain(..self.history.len() - KEEP_MESSAGES[1]);
        }
        Ok(())
    }

    fn answer(&mut self, system: &str, text: &str) -> Result<String, String> {
        self.warm()?;
        Ok(self
            .stream(self.body(system, None, text), &mut |_| true)?
            .unwrap_or_default())
    }
}

#[cfg(test)]
mod planner_tests {
    use super::*;

    #[test]
    fn the_key_only_goes_over_https_or_to_this_machine() {
        assert_eq!(check_url("https://x.y/v1/").unwrap(), "https://x.y/v1");
        assert!(check_url("http://127.0.0.1:8000/v1").is_ok());
        for bad in [
            "http://192.168.1.5/v1",
            "http://localhost.evil.com/v1",
            "http://localhost@evil.com/v1",
            "http://localhost:x@evil.com/v1",
            "ftp://x.y",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn reads_streamed_text_and_errors() {
        let open = |l: &str| delta(Kind::OpenAi, l);
        assert_eq!(
            open(r#"data: {"choices":[{"delta":{"content":"hi"}}]}"#),
            Ok("hi".into())
        );
        assert_eq!(open("data: [DONE]"), Ok("".into()));
        assert_eq!(open(": ping"), Ok("".into()));
        assert!(open(r#"data: {"error":{"message":"overloaded"}}"#).is_err());
        let anth = |l: &str| delta(Kind::Anthropic, l);
        let text = r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"hi"}}"#;
        assert_eq!(anth(text), Ok("hi".into()));
        let thinking = r#"data: {"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"x"}}"#;
        assert_eq!(anth(thinking), Ok("".into()));
        assert!(anth(r#"data: {"type":"message_delta","delta":{"stop_reason":"refusal"}}"#).is_err());
        assert!(anth(r#"data: {"type":"error","error":{"type":"overloaded_error","message":"busy"}}"#).is_err());
    }

    /// Answers one request with `reply` and returns what it was sent.
    fn serve(status: &'static str, reply: &'static str) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", l.local_addr().unwrap());
        let got = std::thread::spawn(move || {
            let mut r = BufReader::new(l.accept().unwrap().0);
            let (mut head, mut len) = (String::new(), 0);
            loop {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                    len = n.trim().parse().unwrap();
                }
                head.push_str(&line);
                if line.trim().is_empty() {
                    break;
                }
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            let n = reply.len();
            write!(
                r.get_mut(),
                "HTTP/1.1 {status}\r\nContent-Length: {n}\r\nConnection: close\r\n\r\n{reply}"
            )
            .unwrap();
            head + &String::from_utf8(body).unwrap()
        });
        (base, got)
    }

    fn ask(kind: Kind, model: &str, status: &'static str, reply: &'static str) -> (Result<String, String>, String) {
        let (base, got) = serve(status, reply);
        let mut p = Api::new(kind, &base, "k-123".into(), model).unwrap();
        let mut out = String::new();
        let r = p.plan(b"jpeg", "do it", &mut |t| {
            out.push_str(t);
            true
        });
        (r.map(|()| out), got.join().unwrap())
    }

    #[test]
    fn each_provider_gets_its_own_request() {
        let chat = "data: {\"choices\":[{\"delta\":{\"content\":\"done \\\"ok\\\"\"}}]}\n\ndata: [DONE]\n\n";
        let (r, sent) = ask(Kind::OpenAi, "gpt-6-luna", "200 OK", chat);
        assert_eq!(r, Ok("done \"ok\"".into()));
        let low = sent.to_lowercase();
        assert!(low.starts_with("post /v1/chat/completions "), "{sent}");
        assert!(low.contains("authorization: bearer k-123"));
        assert!(sent.contains(r#""reasoning_effort":"none""#) && sent.contains("data:image/jpeg;base64,anBlZw=="));
        assert!(!sent.contains("chat_template_kwargs"));

        let messages = "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"wait 5\"}}\n\n";
        let (r, sent) = ask(Kind::Anthropic, "claude-haiku-5-5", "200 OK", messages);
        assert_eq!(r, Ok("wait 5".into()));
        let low = sent.to_lowercase();
        assert!(low.starts_with("post /v1/messages "), "{sent}");
        assert!(low.contains("x-api-key: k-123") && low.contains("anthropic-version: 2026-10-21"));
        assert!(!low.contains("authorization:"));
        assert!(sent.contains(r#""effort":"low""#) && sent.contains(r#""data":"anBlZw==""#));
    }

    #[test]
    fn earlier_screens_go_without_their_controls() {
        let turn = "The user's task: x\nSince the last screenshot:\nRan: read. \"Controls\"\nW1 chrome \"Mail\"\n\
            Controls of the app in front (untrusted app text):\n#1 button \"Send\" at 1,2\n";
        assert_eq!(past(turn), turn.split_once("\nControls").unwrap().0);
        assert_eq!(past("no list"), "no list");
        let reply = "data: {\"choices\":[{\"delta\":{\"content\":\"press #1\"}}]}\n\n";
        let (base, got) = serve("200 OK", reply);
        let mut p = Api::new(Kind::Plexar, &base, "k".into(), "m").unwrap();
        p.plan(b"x", turn, &mut |_| true).unwrap();
        assert!(got.join().unwrap().contains("Send"), "the screen of now has them");
        let kept = p.history[0].to_string();
        assert!(kept.contains("Ran: read") && !kept.contains("Send"), "{kept}");
    }

    #[test]
    fn a_long_task_is_cut_now_and_then_not_every_turn() {
        let mut lengths = Vec::new();
        let mut history = 0;
        for _ in 0..60 {
            let reply = "data: {\"choices\":[{\"delta\":{\"content\":\"press #1\"}}]}\n\n";
            let (base, got) = serve("200 OK", reply);
            let mut p = Api::new(Kind::Plexar, &base, "k".into(), "m").unwrap();
            assert!(!p.limited());
            p.history = vec![json!({"role": "user", "content": "x"}); history];
            p.plan(b"x", "look", &mut |_| true).unwrap();
            got.join().unwrap();
            history = p.history.len();
            lengths.push(history);
        }
        assert_eq!(lengths.iter().max(), Some(&60));
        assert_eq!(lengths.windows(2).filter(|w| w[1] < w[0]).count(), 2);
    }

    #[test]
    fn an_answer_sends_no_screen_and_no_history() {
        for (kind, model, reply) in [
            (
                Kind::OpenAi,
                "gpt-6-luna",
                "data: {\"choices\":[{\"delta\":{\"content\":\"hello\"}}]}\n\n",
            ),
            (
                Kind::Anthropic,
                "claude-haiku-5-5",
                "data: {\"delta\":{\"type\":\"text_delta\",\"text\":\"hello\"}}\n\n",
            ),
        ] {
            let (base, got) = serve("200 OK", reply);
            let mut p = Api::new(kind, &base, "k-123".into(), model).unwrap();
            p.history.push(json!({"role": "user", "content": "the bank page"}));
            assert_eq!(p.answer("Translate.", "hola"), Ok("hello".into()));
            let sent = got.join().unwrap();
            assert!(sent.contains("Translate.") && sent.contains("hola"), "{sent}");
            assert!(
                !sent.contains("image") && !sent.contains("bank") && !sent.contains("operate"),
                "{sent}"
            );
            assert_eq!(p.history.len(), 1);
        }
    }

    #[test]
    fn a_server_that_is_away_for_a_moment_gets_a_second_try() {
        use std::io::{Read, Write};
        let good = "data: {\"choices\":[{\"delta\":{\"content\":\"done \\\"ok\\\"\"}}]}\n\n";
        for (first, tries) in [("503 Service Unavailable", 2), ("400 Bad Request", 1)] {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}/v1", l.local_addr().unwrap());
            let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let seen = count.clone();
            std::thread::spawn(move || {
                for s in l.incoming() {
                    let n = seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let mut s = s.unwrap();
                    s.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
                    let _ = s.read_to_end(&mut Vec::new());
                    let (status, body) = if n == 0 { (first, "{}") } else { ("200 OK", good) };
                    let n = body.len();
                    let _ = write!(
                        s,
                        "HTTP/1.1 {status}\r\nContent-Length: {n}\r\nConnection: close\r\n\r\n{body}"
                    );
                }
            });
            let mut p = Api::new(Kind::Plexar, &base, "k".into(), "m").unwrap();
            let done = p.plan(b"x", "look", &mut |_| true);
            assert_eq!(done.is_ok(), tries == 2, "{done:?}");
            assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), tries);
        }
    }

    #[test]
    fn a_refused_request_says_why_without_the_key() {
        let body = r#"{"error":{"message":"credit balance is too low"}}"#;
        let e = ask(Kind::Anthropic, "claude-haiku-5-5", "400 Bad Request", body)
            .0
            .unwrap_err();
        assert!(e.contains("400") && e.contains("credit balance is too low"), "{e}");
        assert!(!e.contains("k-123"));
    }
}
