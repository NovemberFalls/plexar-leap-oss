//! Hands a job to a coding agent on this computer. It works alone in a new
//! folder, and Windows keeps it from writing elsewhere: Codex with its own
//! sandbox (which leaves the temp folder open), the others behind Leap's fence.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::api::Api;
use crate::planner::quiet;
use crate::{claude, codex, fence, keys};

const LIMIT: Duration = Duration::from_secs(40 * 60);

const RULES: &str = "You work alone in this new, empty folder. Nobody can answer questions: decide, and say what you assumed.
- Only make files here. Do not try to get around a refusal.
- Look up facts such as sizes on the web, from the maker when possible, and name the source. Never make a measurement up: if you cannot find one, say so clearly.
- For a 3D model write a Python script for Blender and run it with --background --factory-startup --python. If Blender is installed it is in C:\\Program Files\\Blender Foundation. Work in millimeters, put the sizes at the top of the script, export an STL, then load it again and check that its size is right and that it is closed (every edge has two faces). Also render one picture of it as preview.png, look at it, and compare every part with the job. If you could not look at it, say so at the end.
- Run or test what you made before you finish.
- End with a short message in plain words, 80 words at most, no markdown: what you made, the name of the main file, and what is not certain or not checked.

The job:
";

/// The harness takes a model of one's own for blind and half as large.
const PICTURES: &str = "\
- id: llm-pi-ai
  config:
    providers: !!js |-
      ({ byo: {
        displayName: 'Plexar',
        apiKeyEnv: 'PLEXAR_BYO_API_KEY',
        api: 'openai-completions',
        baseURL: process.env.PLEXAR_BYO_BASE_URL,
        models: [{
          id: process.env.PLEXAR_BYO_MODEL, name: 'Plexar', input: ['text', 'image'],
          contextWindow: 262144, maxTokens: 32768,
        }],
      } })
";

/// A new folder named after the job.
pub fn folder(root: &Path, job: &str) -> Result<PathBuf, String> {
    let words: Vec<String> = (job.split(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let mut name: String = words.join("-").chars().take(40).collect();
    // Also keeps clear of names Windows reserves, such as "con".
    name = format!("job-{}", name.trim_matches('-'));
    std::fs::create_dir_all(root).map_err(|e| format!("{}: {e}", root.display()))?;
    for n in 1..1000 {
        let dir = root.join(if n == 1 { name.clone() } else { format!("{name}-{n}") });
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("{}: {e}", dir.display())),
        }
    }
    Err(format!("too many folders named {name}"))
}

/// Documents\Leap
pub fn root() -> Result<PathBuf, String> {
    let home = std::env::var("USERPROFILE").map_err(|_| "no home folder")?;
    Ok(PathBuf::from(home).join("Documents").join("Leap"))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Agent {
    Codex,
    Claude,
    Harness,
}

impl Agent {
    /// The first one that is ready is used, unless the user chose another.
    pub const ALL: [Agent; 3] = [Agent::Codex, Agent::Claude, Agent::Harness];

    pub fn name(self) -> &'static str {
        match self {
            Agent::Codex => "Codex",
            Agent::Claude => "Claude Code",
            Agent::Harness => "Plexar Harness",
        }
    }

    fn exe(self) -> Option<PathBuf> {
        match self {
            Agent::Codex => codex::exe(),
            Agent::Claude => claude::exe().ok(),
            Agent::Harness => harness().map(|h| h.join("node\\node.exe")).filter(|n| n.is_file()),
        }
    }

    pub fn ready(self) -> bool {
        self.exe().is_some() && (self != Agent::Harness || keys::get("PLEXAR_API_KEY").is_some())
    }

    /// The one named `wish` when it is ready, else the first that is.
    pub fn pick(wish: &str) -> Option<Agent> {
        let ready = || Agent::ALL.into_iter().filter(|a| a.ready());
        ready().find(|a| a.name() == wish).or_else(|| ready().next())
    }

    fn command(self, dir: &Path) -> Result<Command, String> {
        let exe = self.exe().ok_or("it is not installed")?;
        if self == Agent::Codex {
            let mut cmd = Command::new(exe);
            cmd.args(["exec", "--skip-git-repo-check", "--ephemeral", "--ignore-user-config"])
                .args(["--sandbox", "workspace-write", "--color", "never"])
                .args(["-c", "windows.sandbox=\"unelevated\"", "-c", "web_search=\"live\"", "-"]);
            for k in codex::BILLED_ENV {
                cmd.env_remove(k);
            }
            return Ok(cmd);
        }
        let tmp = opened("tmp")?;
        fence::open(dir)?;
        let mut cmd = fence::command(&exe)?;
        cmd.env("TEMP", &tmp).env("TMP", &tmp);
        if self == Agent::Claude {
            // Allowed everything, because the fence decides what it can change.
            cmd.args([
                "-p",
                "--permission-mode",
                "bypassPermissions",
                "--no-session-persistence",
            ])
            .args(["--strict-mcp-config", "--setting-sources", ""])
            .env("CLAUDE_CODE_TMPDIR", &tmp)
            .env_remove("CLAUDECODE");
            for k in claude::BILLED_ENV {
                cmd.env_remove(k);
            }
            return Ok(cmd);
        }
        let runtime = harness().ok_or("it is not installed")?;
        let cli = runtime.join("harness\\packages\\bundle\\plexar\\cli");
        let home = opened("harness")?;
        let mut setup = Command::new(&exe);
        setup.arg(cli.join("setup.mjs")).arg("profiles").env("DSH_HOME", &home);
        // Every time: an update of the harness changes what it needs.
        if !quiet(&mut setup).output().is_ok_and(|o| o.status.success()) {
            return Err("its setup failed; install it again".into());
        }
        let pictures = home.join("pictures.yml");
        std::fs::write(&pictures, PICTURES).map_err(|e| e.to_string())?;
        let [base, key, model] = Api::plexar_login()?;
        cmd.arg(cli.join("plexar-harness.mjs"))
            .args(["-p", "-m", "full-access", "--no-thinking"]);
        // Harness 0.5.4+ emits structured JSON lines; keep 0.5.3 working too.
        if cli.join("json-run.mjs").is_file() {
            cmd.arg("--json");
        }
        cmd.arg("--patch")
            .arg(&pictures)
            .env("DSH_HOME", &home)
            .env("PLEXAR_HARNESS_SETTINGS", home.join("leap.json"))
            .env("PLEXAR_BYO_BASE_URL", base)
            .env("PLEXAR_BYO_MODEL", model)
            .env("PLEXAR_BYO_API_KEY", key)
            .env("PLEXAR_BYO_IMAGES", "1")
            .env("PLEXAR_BYO_CONTEXT", "262144")
            .env("NO_COLOR", "1");
        Ok(cmd)
    }
}

/// A variable that holds a secret, by its name.
fn is_key(name: &str) -> bool {
    let name = name.to_uppercase();
    let secret = ["KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "CREDENTIALS"];
    !name.starts_with("CLAUDE_") && name.split('_').any(|w| secret.contains(&w) || w.ends_with("APIKEY"))
}

/// Where the installed Plexar Harness keeps its programs.
pub fn harness() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Plexar Harness\\plexar-runtime");
    dir.is_dir().then_some(dir)
}

/// A folder of Leap's own that an agent may write in.
fn opened(name: &str) -> Result<PathBuf, String> {
    let home = std::env::var("USERPROFILE").map_err(|_| "no home folder")?;
    let dir = PathBuf::from(home).join(".plexar-leap").join("agent").join(name);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    fence::open(&dir)?;
    Ok(dir)
}

/// Do the job in the new folder `dir` and wait for it. Ok: what the agent says it made.
pub fn work(agent: Agent, dir: &Path, job: &str, stopped: &dyn Fn() -> bool) -> Result<String, String> {
    let cmd = agent.command(dir).map_err(|e| format!("{}: {e}", agent.name()))?;
    let said = wait(cmd, agent.name(), dir, job, stopped)?;
    if agent == Agent::Harness {
        harness_answer(&said)
    } else {
        Ok(said)
    }
}

/// Parses Harness 0.5.4 `--json` output's final `result` line, falling back to 0.5.3 `● ` bullets.
fn harness_answer(said: &str) -> Result<String, String> {
    if let Some(line) = said.lines().rev().find(|l| !l.trim().is_empty())
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim())
        && v["type"] == "result"
    {
        return match v["state"].as_str() {
            Some("done") => {
                let msg = v["message"].as_str().unwrap_or_default().trim();
                if !msg.is_empty() {
                    return Ok(msg.to_string());
                }
                let files: Vec<&str> = v["files"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|f| f.as_str())
                    .collect();
                Ok(if files.is_empty() {
                    "Done.".into()
                } else {
                    format!("Updated {}", files.join(", "))
                })
            }
            _ => Err(v["error"]
                .as_str()
                .filter(|e| !e.is_empty())
                .unwrap_or("Plexar Harness did not finish")
                .to_string()),
        };
    }
    Ok(last(said))
}

/// The harness prints its whole work; each step and message begins with a dot.
fn last(said: &str) -> String {
    let end = said.rsplit("\n● ").next().unwrap_or(said);
    end.trim().trim_start_matches("● ").replace("\n  ", "\n")
}

fn wait(mut cmd: Command, name: &str, dir: &Path, job: &str, stopped: &dyn Fn() -> bool) -> Result<String, String> {
    let err = |e: std::io::Error| format!("{name}: {e}");
    // It reads pages of strangers, so it gets no keys but the ones it was given above and its own sign-in.
    let given: Vec<_> = cmd.get_envs().map(|(k, _)| k.to_os_string()).collect();
    for (k, _) in std::env::vars_os() {
        if is_key(&k.to_string_lossy()) && !given.contains(&k) {
            cmd.env_remove(k);
        }
    }
    let log = dir.join("leap-log.txt");
    cmd.current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(File::create(&log).map_err(err)?);
    let mut child = quiet(&mut cmd).spawn().map_err(err)?;
    let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
    let reader = std::thread::spawn(move || {
        let mut said = Vec::new();
        let _ = stdout.map(|mut o| o.read_to_end(&mut said));
        String::from_utf8_lossy(&said).trim().to_string()
    });
    if let Some(mut stdin) = stdin {
        // When it is gone already, its exit code tells.
        let _ = stdin.write_all(format!("{RULES}{job}\n").as_bytes());
    }
    let until = Instant::now() + LIMIT;
    let status = loop {
        if let Some(s) = child.try_wait().map_err(err)? {
            break s;
        }
        let late = Instant::now() > until;
        if late || stopped() {
            // With everything it started, such as Blender.
            let _ = quiet(Command::new("taskkill").args(["/T", "/F", "/PID", &child.id().to_string()])).output();
            let _ = child.kill();
            let _ = child.wait();
            return Err(if late { "it took too long" } else { "stopped by you" }.into());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let said = reader.join().unwrap_or_default();
    if !status.success() || said.is_empty() {
        return Err(format!("{name} did not finish. Its log: {}", log.display()));
    }
    Ok(said)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_known_by_their_name() {
        for k in ["GITHUB_TOKEN", "AWS_SECRET_ACCESS_KEY", "LEAP_API_KEY", "db_password"] {
            assert!(is_key(k), "{k}");
        }
        for k in ["PATH", "KEYBOARD", "CLAUDE_CODE_OAUTH_TOKEN", "USERPROFILE"] {
            assert!(!is_key(k), "{k}");
        }
    }

    #[test]
    fn every_job_gets_its_own_folder_inside_the_root() {
        let root = std::env::temp_dir().join(format!("leap-agent-{}", std::process::id()));
        let a = folder(&root, "A case: ..\\..\\x / for my iPhone!").unwrap();
        assert_eq!(a, root.join("job-a-case-x-for-my-iphone"));
        assert_eq!(
            folder(&root, "a case x for my iphone").unwrap(),
            root.join("job-a-case-x-for-my-iphone-2")
        );
        assert_eq!(folder(&root, "...").unwrap(), root.join("job-"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_the_last_message_of_the_harness_is_shown() {
        let said = "● pwsh(python x.py)\n  ⎿ ok\n    … +3 lines\n\n● I made x.py.\n\n  It is tested.";
        assert_eq!(last(said), "I made x.py.\n\nIt is tested.");
        assert_eq!(last("● Done"), "Done");
    }

    #[test]
    fn harness_json_result_and_legacy_bullets_both_parse() {
        let ok_json = "{\"type\":\"message\",\"text\":\"hi\"}\n{\"type\":\"result\",\"state\":\"done\",\"message\":\"Built app.py\",\"files\":[\"app.py\"],\"error\":null}";
        assert_eq!(harness_answer(ok_json).unwrap(), "Built app.py");
        let files_only = "{\"type\":\"result\",\"state\":\"done\",\"message\":\"\",\"files\":[\"a.py\",\"b.py\"]}";
        assert_eq!(harness_answer(files_only).unwrap(), "Updated a.py, b.py");
        let failed = "{\"type\":\"result\",\"state\":\"failed\",\"message\":\"\",\"error\":\"out of tokens\"}";
        assert_eq!(harness_answer(failed).unwrap_err(), "out of tokens");
        assert_eq!(harness_answer("● Done"), Ok("Done".into()));
    }

    #[test]
    #[cfg(windows)]
    fn a_job_that_fails_or_is_stopped_says_so() {
        let dir = folder(&std::env::temp_dir(), "leap agent test").unwrap();
        // It ends at once with an error.
        let run = |stop: bool| {
            wait(
                Command::new("C:\\Windows\\System32\\where.exe"),
                "X",
                &dir,
                "x",
                &|| stop,
            )
        };
        let e = run(false).unwrap_err();
        assert!(e.contains("leap-log.txt"), "{e}");
        assert!(run(true).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
