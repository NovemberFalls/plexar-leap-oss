//! `leap`: Plexar Leap in a terminal, for scripts and tests. The app is
//! `clients/app`.

use std::io::{BufRead, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use leap_core::consent::Gate;
use leap_core::protocol::Mode;
use plexar_leap::agent::{self, Agent};
use plexar_leap::engine::{Answer, Question, Ui};
use plexar_leap::quick::{self, First};
use plexar_leap::run::{Job, run};
use plexar_leap::{fence, planner};

const USAGE: &str =
    "usage: leap [--task TEXT] [--app NAME] [--mode drive|background|dry-run] [--planner SPEC] [--yes] [--fake]

  --task TEXT     do this and exit; without it, Leap asks for tasks
  --app NAME      see and use this app only, e.g. notepad
  --mode MODE     drive (default) uses your mouse and keyboard
                  background acts in --app while you keep working
                  dry-run shows the steps and touches nothing
  --planner SPEC  claude[:haiku|sonnet|opus]  your Claude plan (default)
                  chatgpt[:MODEL]             your ChatGPT plan
                  plexar[:MODEL]              PLEXAR_API_KEY
                  openai[:MODEL]              OPENAI_API_KEY; billed to you
                  anthropic[:MODEL]           ANTHROPIC_API_KEY; billed to you
                  api:MODEL                   another OpenAI-compatible server:
                                              LEAP_API_URL, LEAP_API_KEY
                  demo                        scripted, offline
  --yes           accept who receives the screen without being asked
  --fake          a simulated desktop: nothing captured or touched

Press Esc twice to stop everything.";

struct Args {
    job: Job,
    task: Option<String>,
    planner: String,
    yes: bool,
}

fn parse(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut a = Args {
        job: Job {
            mode: Mode::Drive,
            app: None,
            fake: false,
        },
        task: None,
        planner: "claude".into(),
        yes: false,
    };
    let mut it = args.into_iter();
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--app" => a.job.app = Some(value()?),
            "--task" => a.task = Some(value()?),
            "--planner" => a.planner = value()?,
            "--mode" => {
                a.job.mode = match value()?.as_str() {
                    "dry-run" => Mode::DryRun,
                    "background" => Mode::Background,
                    "drive" => Mode::Drive,
                    _ => return Err("mode is drive, background or dry-run".into()),
                }
            }
            "--yes" => a.yes = true,
            "--fake" => a.job.fake = true,
            _ => return Err(USAGE.into()),
        }
    }
    if a.job.mode == Mode::Background && a.job.app.is_none() {
        return Err("background mode works in one app: add --app NAME".into());
    }
    if a.task.as_ref().is_some_and(|t| t.trim().is_empty()) {
        return Err("--task needs some text".into());
    }
    Ok(a)
}

/// Lines typed in the terminal: tasks while idle, answers while one runs.
type Typed = Arc<Mutex<Receiver<String>>>;

struct Terminal(Typed);

impl Ui for Terminal {
    fn line(&mut self, text: String) {
        println!("{text}");
    }

    fn ask(&mut self, q: &Question, stop: &AtomicBool) -> Answer {
        let typed = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        while typed.try_recv().is_ok() {} // typed before the question: not an answer
        let more = if q.unknown {
            ", a = yes to all unnamed targets in this task"
        } else {
            ""
        };
        print!("Allow {}?  Why: {}  (y = yes, n = stop{more}) ", q.what, q.why);
        let _ = std::io::stdout().flush();
        while !stop.load(Ordering::Relaxed) {
            match typed.recv_timeout(Duration::from_millis(50)) {
                Ok(s) => {
                    return match s.trim().to_lowercase().as_str() {
                        "y" | "yes" => Answer::Yes,
                        "a" | "all" => Answer::YesToUnnamed,
                        _ => Answer::No,
                    };
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        Answer::No
    }

    fn panel(&mut self, panel: serde_json::Value) {
        println!("Chart: {}", panel["title"].as_str().unwrap_or("closed"));
    }

    fn code(&mut self, job: &str) -> Result<String, String> {
        let who =
            Agent::pick(&std::env::var("LEAP_AGENT").unwrap_or_default()).ok_or("no coding agent is installed")?;
        let dir = agent::folder(&agent::root()?, job)?;
        println!("{} works in {}: {job}", who.name(), dir.display());
        agent::work(who, &dir, job, &|| false)
    }
}

fn start(a: Args) -> Result<(), String> {
    let mut planner = planner::make(&a.planner)?;
    println!("Plexar Leap, planning with {}. Esc twice stops.", planner.name());
    if !a.job.fake {
        #[cfg(windows)]
        leap_windows::win::init()?;
        let to: Vec<String> = planner.recipient().into_iter().collect();
        Gate::terminal(a.yes).check(&to, &mut |l| println!("{l}"))?;
    }
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                return;
            }
        }
    });
    let typed: Typed = Arc::new(Mutex::new(rx));
    let mut go = |task: &str| {
        let stop = Arc::new(AtomicBool::new(false));
        run(
            &a.job,
            &mut First::new(quick::parse(task), planner.as_mut()),
            Terminal(typed.clone()),
            task,
            &stop,
            &mut |n| println!("{n}"),
        )
    };
    if let Some(task) = &a.task {
        println!("{}", go(task)?);
        return Ok(());
    }
    loop {
        print!("\nWhat should I do? (empty line quits) ");
        let _ = std::io::stdout().flush();
        let task = typed.lock().unwrap_or_else(PoisonError::into_inner).recv();
        match task {
            Ok(t) if !t.trim().is_empty() => println!("{}", go(&t).unwrap_or_else(|e| e)),
            _ => return Ok(()),
        }
    }
}

fn main() {
    if let Some(code) = fence::started() {
        std::process::exit(code);
    }
    if let Err(e) = parse(std::env::args().skip(1)).and_then(start) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
