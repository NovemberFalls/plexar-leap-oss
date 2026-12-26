//! Leap on a whole Linux desktop: a virtual X server with a window manager, a
//! text editor and the GTK fixture. Run by `clients/linux/scripts/e2e.sh`.
#![cfg(target_os = "linux")]

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use leap_core::protocol::Mode;
use plexar_leap::engine::{Answer, Question, Ui};
use plexar_leap::keys;
use plexar_leap::planner::{OnText, Planner};
use plexar_leap::run::{Job, run};
use serde_json::Value;

const TYPED: &str = "Hello from Leap, 5 < 6 & café";

struct Script {
    turn: usize,
    seen: Vec<String>,
}

/// The `W1` or `#7` that begins the first line with all of `parts`.
fn id(text: &str, parts: &[&str]) -> String {
    let line = text.lines().find(|l| parts.iter().all(|p| l.contains(p)));
    let id = line.and_then(|l| l.split(' ').next());
    id.unwrap_or_else(|| panic!("no {parts:?} in:\n{text}")).into()
}

impl Planner for Script {
    fn name(&self) -> String {
        "script".into()
    }
    fn recipient(&self) -> Option<String> {
        None
    }
    fn plan(&mut self, jpeg: &[u8], text: &str, on_text: OnText) -> Result<(), String> {
        self.turn += 1;
        if let Ok(dir) = std::env::var("LEAP_E2E_SEEN") {
            std::fs::write(format!("{dir}/{}.jpg", self.turn), jpeg).unwrap();
            std::fs::write(format!("{dir}/{}.txt", self.turn), text).unwrap();
        }
        self.seen.push(text.into());
        let editor = || id(text, &["Mousepad"]);
        let fixture = || id(text, &["Fixture leap-fixture"]);
        on_text(&match self.turn {
            1 => "open \"Mousepad\"\n".into(),
            2 => format!("type \"{TYPED}\"\n"),
            3 => format!("window {} left\n", editor()),
            4 => "read\n".into(),
            5 => format!("window {} front\n", fixture()),
            6 => format!("press {}\n", id(text, &["button", "Press me"])),
            7 => format!("type {} \"Ann\"\n", id(text, &["field", "Name"])),
            8 => format!("window {} minimize\nwindow {} maximize\n", fixture(), editor()),
            _ => "done \"finished\"\n".into(),
        });
        Ok(())
    }
}

struct Yes;

impl Ui for Yes {
    fn line(&mut self, text: String) {
        println!("{text}");
    }
    fn ask(&mut self, q: &Question, _: &AtomicBool) -> Answer {
        println!("  asked: {} ({})", q.what, q.why);
        Answer::Yes
    }
}

fn on() -> bool {
    std::env::var("LEAP_LINUX_E2E").as_deref() == Ok("1")
}

#[test]
fn works_on_the_whole_desktop() {
    if !on() {
        eprintln!("skipped: run clients/linux/scripts/e2e.sh");
        return;
    }
    let job = Job {
        mode: Mode::Drive,
        app: None,
        fake: false,
    };
    let stop = Arc::new(AtomicBool::new(false));
    let mut script = Script {
        turn: 0,
        seen: Vec::new(),
    };
    let done = run(&job, &mut script, Yes, "test", &stop, &mut |n| println!("{n}"));
    assert_eq!(done, Ok("done: finished".into()));
    let seen = |turn: usize, part: &str| {
        let text = &script.seen[turn - 1];
        assert!(text.contains(part), "turn {turn} has no {part:?}:\n{text}");
    };
    seen(2, "Mousepad is open as W");
    seen(4, "is there now, on display 1");
    seen(5, TYPED);
    seen(9, "is maximized");
    let all = script.seen.join("\n");
    assert!(!all.contains("Not as you wrote it"), "{all}");
    assert!(!all.contains("hunter2"), "a password was read:\n{all}");
    let state = std::fs::read_to_string(std::env::var("LEAP_FIXTURE_STATUS").unwrap()).unwrap();
    let state: Value = serde_json::from_str(&state).unwrap();
    assert_eq!((&state["pressed"], &state["name"]), (&1.into(), &"Ann".into()));
}

/// Pages refuse text set from outside, so it is typed there.
struct Browser {
    name: &'static str,
    page: String,
    turn: usize,
    seen: Vec<String>,
}

impl Planner for Browser {
    fn name(&self) -> String {
        "script".into()
    }
    fn recipient(&self) -> Option<String> {
        None
    }
    fn plan(&mut self, _: &[u8], text: &str, on_text: OnText) -> Result<(), String> {
        self.turn += 1;
        self.seen.push(text.into());
        on_text(&match self.turn {
            1 => format!("open \"{}\"\nwait 5000\n", self.name),
            2 => format!("press ctrl+l\ntype \"{}\\n\"\nwait 2000\n", self.page),
            3 => "read\n".into(),
            4 => format!("type {} \"boats\"\n", id(text, &["field", "Search notes"])),
            5 => format!("press {}\n", id(text, &["button", "Find it"])),
            _ => "done \"finished\"\n".into(),
        });
        Ok(())
    }
}

#[test]
fn reads_and_fills_in_a_page() {
    if !on() {
        return;
    }
    let page = concat!("file://", env!("CARGO_MANIFEST_DIR"), "/../linux/fixtures/page.html");
    for name in ["Chromium", "Firefox ESR"] {
        let mut b = Browser {
            name,
            page: page.into(),
            turn: 0,
            seen: Vec::new(),
        };
        let job = Job {
            mode: Mode::Drive,
            app: None,
            fake: false,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let done = run(&job, &mut b, Yes, "test", &stop, &mut |n| println!("{n}"));
        assert_eq!(done, Ok("done: finished".into()));
        let read = &b.seen[3];
        assert!(
            read.contains("The old ferry leaves at 7:40 each morning."),
            "{name}:\n{read}"
        );
        assert!(
            read.contains("bring a blue umbrella"),
            "{name}: not what is out of sight:\n{read}"
        );
        assert!(b.seen[5].contains("Pressed boats"), "{name}:\n{}", b.seen[5]);
        assert!(!b.seen.join("").contains("hunter2"), "{name}: a password was read");
    }
}

#[test]
fn a_key_is_kept_in_the_desktops_store() {
    if !on() {
        return;
    }
    const NAME: &str = "LEAP_TEST_KEY";
    assert_eq!(keys::get(NAME), None);
    keys::save(NAME, " first ").unwrap();
    keys::save(NAME, "second").unwrap();
    assert_eq!(keys::get(NAME).as_deref(), Some("second"));
    keys::remove(NAME);
    assert_eq!(keys::get(NAME), None);
}
