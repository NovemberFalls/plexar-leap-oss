//! Hands a job to the user's own Codex. It works alone in a new folder, and
//! Windows keeps its commands from writing elsewhere (the temp folder is open
//! too). Claude Code has no such sandbox on Windows, so it is not used here.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::codex;
use crate::planner::quiet;

const LIMIT: Duration = Duration::from_secs(40 * 60);

const RULES: &str = "You work alone in this new, empty folder. Nobody can answer questions: decide, and say what you assumed.
- Only make files here. Do not try to get around a refusal.
- Look up facts such as sizes on the web, from the maker when possible, and name the source. Never make a measurement up: if you cannot find one, say so clearly.
- For a 3D model write a Python script for Blender and run it with --background --factory-startup --python. If Blender is installed it is in C:\\Program Files\\Blender Foundation. Work in millimeters, put the sizes at the top of the script, export an STL, then load it again and check that its size is right and that it is closed (every edge has two faces). Also render one picture of it as preview.png and look at it.
- Run or test what you made before you finish.
- End with a short message in plain words, 80 words at most, no markdown: what you made, the name of the main file, and what is not certain or not checked.

The job:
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

/// Whether there is an agent for `work`.
pub fn ready() -> Result<PathBuf, String> {
    codex::exe().ok_or_else(|| {
        "no coding agent that can work alone: install Codex (npm i -g @openai/codex) and sign in with codex login"
            .into()
    })
}

/// Do the job in `dir` and wait for it. Ok: what the agent says it made.
pub fn work(exe: &Path, dir: &Path, job: &str, stopped: &dyn Fn() -> bool) -> Result<String, String> {
    let err = |e: std::io::Error| format!("Codex: {e}");
    let log = dir.join("leap-log.txt");
    let mut cmd = Command::new(exe);
    cmd.args(["exec", "--skip-git-repo-check", "--ephemeral", "--ignore-user-config"])
        .args(["--sandbox", "workspace-write", "--color", "never"])
        .args(["-c", "windows.sandbox=\"unelevated\"", "-c", "web_search=\"live\"", "-"])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(File::create(&log).map_err(err)?);
    for k in codex::BILLED_ENV {
        cmd.env_remove(k);
    }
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
        return Err(format!("Codex did not finish. Its log: {}", log.display()));
    }
    Ok(said)
}

#[cfg(test)]
mod tests {
    use super::*;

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
    #[cfg(windows)]
    fn a_job_that_fails_or_is_stopped_says_so() {
        let dir = folder(&std::env::temp_dir(), "leap agent test").unwrap();
        // Not Codex: it ends at once with an error.
        let e = work(Path::new("C:\\Windows\\System32\\where.exe"), &dir, "x", &|| false).unwrap_err();
        assert!(e.contains("leap-log.txt"), "{e}");
        let e = work(Path::new("C:\\Windows\\System32\\where.exe"), &dir, "x", &|| true);
        assert!(e.is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
