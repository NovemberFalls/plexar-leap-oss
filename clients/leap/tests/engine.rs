//! The engine and the unchanged client together, on the fake desktop.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use leap_core::backend::AxAction;
use leap_core::fakes::{self, FakeHandles};
use leap_core::privacy::{AxNode, CaptureScope};
use leap_core::protocol::Mode;
use leap_core::runner::FAKE_TARGET;
use leap_core::transport::mem_pair;
use leap_core::{Client, ClientConfig};
use plexar_leap::desktop::{Desktop, Do, View, Win};
use plexar_leap::engine::{Answer, Engine, Question, Shared, Ui};
use plexar_leap::planner::{OnText, Planner};
use plexar_leap::quick::{self, First};

struct Script {
    turns: Vec<&'static str>,
    prompts: Sender<String>,
}

impl Planner for Script {
    fn name(&self) -> String {
        "script".into()
    }
    fn recipient(&self) -> Option<String> {
        None
    }
    fn plan(&mut self, jpeg: &[u8], text: &str, on_text: OnText) -> Result<(), String> {
        assert!(!jpeg.is_empty());
        let _ = self.prompts.send(text.into());
        let reply = if self.turns.is_empty() {
            "wait 1\n"
        } else {
            self.turns.remove(0)
        };
        // In small pieces, as models stream.
        for piece in reply.as_bytes().chunks(3) {
            if !on_text(std::str::from_utf8(piece).unwrap()) {
                break;
            }
        }
        Ok(())
    }
}

struct Say(Answer, Sender<String>);

impl Ui for Say {
    fn line(&mut self, _: String) {}
    fn ask(&mut self, q: &Question, _: &AtomicBool) -> Answer {
        let _ = self.1.send(q.what.clone());
        self.0
    }
    fn code(&mut self, job: &str) -> Result<String, String> {
        Ok(format!("job: {job}"))
    }
}

struct Ran {
    outcome: Result<String, String>,
    desk: FakeHandles,
    prompts: Vec<String>,
    asked: Vec<String>,
}

fn node(role: &str, title: &str, x: i64) -> AxNode {
    AxNode {
        owner: Some(FAKE_TARGET),
        role: role.into(),
        enabled: true,
        title: Some(title.into()),
        rect: [x, 200, 80, 20].map(|v| v as _),
        ..Default::default()
    }
}

fn run(mode: Mode, turns: &[&'static str], answer: Answer) -> Ran {
    run_on(mode, turns, answer, None)
}

fn run_on(mode: Mode, turns: &[&'static str], answer: Answer, desktop: Option<Box<dyn Desktop>>) -> Ran {
    let tree = vec![
        node("button", "Send", 200),
        node("button", "Bold", 300),
        node("field", "Message", 400),
    ];
    run_with(mode, turns, answer, desktop, tree)
}

fn run_with(
    mode: Mode,
    turns: &[&'static str],
    answer: Answer,
    desktop: Option<Box<dyn Desktop>>,
    tree: Vec<AxNode>,
) -> Ran {
    run_late(mode, turns, answer, desktop, tree, None, None)
}

/// `late` shows up on the screen half a second after the first input.
fn run_late(
    mode: Mode,
    turns: &[&'static str],
    answer: Answer,
    desktop: Option<Box<dyn Desktop>>,
    tree: Vec<AxNode>,
    mut late: Option<AxNode>,
    words: Option<(&str, [f64; 4])>,
) -> Ran {
    let (backends, desk) = fakes::backends(Some(FAKE_TARGET));
    *desk.tree.borrow_mut() = tree;
    (desk.words.borrow_mut()).extend(words.map(|(text, at)| (text.to_string(), at)));
    let mut cfg = ClientConfig::new("test");
    cfg.platform = Some("windows".into());
    cfg.mode = mode;
    cfg.drive_consent = true;
    cfg.scope = CaptureScope::Private {
        display: 1,
        binding: FAKE_TARGET,
        name: "app".into(),
    };
    let (a, b) = mem_pair();
    let shared = Shared::default();
    let (prompt_tx, prompts) = channel();
    let (ask_tx, asked) = channel();
    let (out_tx, out): (_, Receiver<Result<String, String>>) = channel();
    let mut script = Script {
        turns: turns.to_vec(),
        prompts: prompt_tx,
    };
    let engine_shared = shared.clone();
    let engine = std::thread::spawn(move || {
        let mut e = Engine::new(b, Say(answer, ask_tx), engine_shared, mode, true, desktop);
        e.accept().unwrap();
        // A first turn "said: ..." is a request that may need no planner.
        let said = script.turns.first().and_then(|t| t.strip_prefix("said: "));
        let quick = said.and_then(quick::parse);
        if said.is_some() {
            script.turns.remove(0);
        }
        // Or "task: ...", which the planner gets.
        let task = script.turns.first().and_then(|t| t.strip_prefix("task: "));
        if task.is_some() {
            script.turns.remove(0);
        }
        let _ = out_tx.send(e.run(&mut First::new(quick, &mut script), task.unwrap_or("do it")));
    });
    let mut c = Client::new(cfg, a, backends);
    c.start(Duration::from_secs(5)).unwrap();
    let mut acted = None;
    let outcome = loop {
        if !desk.posted.borrow().is_empty() {
            let since = *acted.get_or_insert_with(Instant::now);
            if since.elapsed() > Duration::from_millis(200) {
                desk.tree.borrow_mut().extend(late.take());
            }
        }
        if c.pump(Duration::from_millis(2)).is_err() {
            break out.recv().unwrap(); // the engine ended after it said why
        }
        if shared.want_frame.swap(false, Ordering::Relaxed) {
            c.capture(shared.controls.load(Ordering::Relaxed)).unwrap();
        }
        if let Ok(o) = out.try_recv() {
            break o;
        }
    };
    engine.join().unwrap();
    Ran {
        outcome,
        desk,
        prompts: prompts.try_iter().collect(),
        asked: asked.try_iter().collect(),
    }
}

#[test]
fn background_acts_on_controls_and_finishes() {
    let r = run(
        Mode::Background,
        &["press #2\ntype #3 \"hi there\"\n", "done \"typed it\""],
        Answer::No,
    );
    assert_eq!(r.outcome, Ok("done: typed it".into()));
    assert!(r.asked.is_empty(), "{:?}", r.asked);
    let acted = r.desk.acted.borrow();
    assert_eq!(acted[0], ("Bold".into(), AxAction::Press));
    assert_eq!(acted[1], ("Message".into(), AxAction::Insert("hi there".into())));
    assert!(r.prompts[0].contains("#3 field \"Message\""), "{}", r.prompts[0]);
    assert!(r.prompts[1].contains("[typed 8 chars]"), "{}", r.prompts[1]);
}

#[test]
fn a_no_ends_the_task_and_nothing_is_sent() {
    let r = run(Mode::Background, &["press #1\npress #2\n"], Answer::No);
    assert!(r.outcome.unwrap_err().contains("did not allow"));
    assert_eq!(r.asked.len(), 1);
    assert!(r.desk.acted.borrow().is_empty());
}

#[test]
fn a_yes_runs_the_line() {
    let r = run(Mode::Background, &["press #1\n", "done \"sent\"\n"], Answer::Yes);
    assert_eq!(r.outcome, Ok("done: sent".into()));
    assert_eq!(r.desk.acted.borrow()[0].0, "Send");
}

#[test]
fn posted_text_in_background_is_turned_into_a_field_line() {
    let r = run(
        Mode::Background,
        &["type \"lost\"\ndone \"typed\"\n", "press #2\ndone \"ok\"\n"],
        Answer::No,
    );
    assert_eq!(r.outcome, Ok("done: ok".into()), "the first done must not count");
    assert!(r.desk.posted.borrow().is_empty());
    assert!(r.prompts[1].contains("use type #N"));
}

#[test]
fn done_after_a_failed_line_does_not_count() {
    let r = run(
        Mode::Background,
        &["press #3\ndone \"pressed\"\n", "done \"gave up\"\n"],
        Answer::No,
    );
    assert_eq!(r.outcome, Ok("done: gave up".into()));
    assert!(r.prompts[1].contains("Failed: press #3"), "{}", r.prompts[1]);
}

#[test]
fn dry_run_touches_nothing_and_ends_after_one_plan() {
    let r = run(Mode::DryRun, &["press #1\nclick 10 10\n"], Answer::No);
    assert!(r.outcome.unwrap().contains("nothing touched"));
    assert!(r.asked.is_empty());
    assert!(r.desk.acted.borrow().is_empty() && r.desk.posted.borrow().is_empty());
}

#[test]
fn stops_when_nothing_changes() {
    let r = run(Mode::Background, &[], Answer::No);
    assert!(r.outcome.unwrap_err().starts_with("stuck"));
}

/// Two windows; W2 is on another display. Leap covers the right tenth.
struct Desk(Arc<Mutex<Vec<String>>>);

impl Desktop for Desk {
    fn windows(&mut self, _: View) -> Vec<Win> {
        self.0.lock().unwrap().push("look".into());
        let win = |id: &str, display| Win {
            id: id.into(),
            app: "notes".into(),
            title: "Notes".into(),
            display,
            at: Some([0.0, 0.0, 0.5, 0.5]),
        };
        vec![win("W1", 1), win("W2", 2)]
    }
    fn open(&mut self, name: &str) -> Result<String, String> {
        self.0.lock().unwrap().push(format!("open {name}"));
        Ok("open as W3".into())
    }
    fn window(&mut self, id: &str, what: &Do, _: View) -> Result<String, String> {
        self.0.lock().unwrap().push(format!("{id} {what:?}"));
        Ok("there".into())
    }
    fn media(&mut self, key: &str) -> Result<(), String> {
        self.0.lock().unwrap().push(format!("media {key}"));
        Ok(())
    }
    fn read(&mut self) -> Result<String, String> {
        self.0.lock().unwrap().push("read".into());
        Ok("Oil fell.".into())
    }
    fn paste(&mut self, text: &str) -> Result<bool, String> {
        self.0.lock().unwrap().push(format!("paste {}", text.len()));
        match text.chars().next() {
            Some('t') => Ok(false),
            Some('f') => Err("not there".into()),
            _ => Ok(true),
        }
    }
    fn arrived(&self, typed: &str) -> Result<(), String> {
        typed.strip_prefix("lost ").map_or(Ok(()), |t| Err(t.into()))
    }
    fn is_leap(&self, _: View, x: f64, _: f64) -> bool {
        x > 0.9
    }
    fn point(&mut self, _: View, x: f64, _: f64) {
        self.0.lock().unwrap().push(format!("point {x:.2}"));
    }
    fn pointer(&self, _: View) -> Option<(f64, f64)> {
        Some((0.5, 0.25))
    }
    /// After "switch", another window is in front at the second look only.
    fn front(&self) -> Option<isize> {
        let mut did = self.0.lock().unwrap();
        let looks = did.iter().filter(|d| *d == "front").count();
        did.push("front".into());
        let later = did.iter().any(|d| d == "media later");
        Some(if later || looks == 1 && did.iter().any(|d| d == "switch") {
            2
        } else {
            1
        })
    }
    fn remember_front(&mut self) {}
    fn refocus(&mut self) -> Result<(), String> {
        self.0.lock().unwrap().push("refocus".into());
        Ok(())
    }
}

fn desk(turns: &[&'static str], answer: Answer) -> (Ran, Vec<String>) {
    let did = Arc::new(Mutex::new(Vec::new()));
    let r = run_on(Mode::Drive, turns, answer, Some(Box::new(Desk(did.clone()))));
    let mut did = did.lock().unwrap().clone();
    did.retain(|d| d != "front" && d != "look");
    (r, did)
}

#[test]
fn windows_are_moved_and_apps_opened_without_asking() {
    let (r, did) = desk(
        &[
            "window W1 left\nwindow W2 display 1\nopen \"Paint\"\ndone \"too soon\"",
            "done \"arranged\"",
        ],
        Answer::No,
    );
    assert_eq!(r.outcome, Ok("done: arranged".into()));
    assert!(r.asked.is_empty());
    let want = [
        "refocus",
        "W1 Fill([0.0, 0.0, 0.5, 1.0])",
        "W2 Display(1)",
        "open Paint",
    ];
    assert_eq!(did, want);
    assert!(
        r.prompts[0].contains("W2 notes \"Notes\" on display 2"),
        "{}",
        r.prompts[0]
    );
}

#[test]
fn nothing_is_clicked_from_an_old_screenshot_after_a_move() {
    let (r, _) = desk(&["window W1 left\npress #2\n", "done \"ok\"\n"], Answer::Yes);
    assert_eq!(r.outcome, Ok("done: ok".into()));
    assert!(r.desk.acted.borrow().is_empty());
    assert!(r.prompts[1].contains("look at the new screenshot"));
}

#[test]
fn closing_a_window_asks_and_no_keeps_it_open() {
    let (r, did) = desk(&["window W1 close\n"], Answer::No);
    assert!(r.outcome.is_err());
    assert_eq!(r.asked, ["window W1 close"]);
    assert_eq!(did, ["refocus"]);
}

#[test]
fn leaps_own_window_is_never_clicked() {
    let (r, _) = desk(&["click 1270 400\n", "say \"cannot\"\ndone \"ok\"\n"], Answer::Yes);
    assert_eq!(r.outcome, Ok("done: ok".into()));
    assert!(r.desk.posted.borrow().is_empty());
    assert!(r.prompts[1].contains("Leap's own window"));
}

#[test]
fn done_without_doing_anything_is_questioned_once() {
    let r = run(
        Mode::Background,
        &["done \"Chrome is in front\"\n", "done \"it was already\"\n"],
        Answer::No,
    );
    assert_eq!(r.outcome, Ok("done: it was already".into()));
    assert!(r.prompts[1].contains("Nothing has been done yet"), "{}", r.prompts[1]);
}

#[test]
fn an_answer_counts_as_the_work_and_the_planner_knows_it_was_given() {
    let r = run(
        Mode::Background,
        &["say \"Oil fell.\\nTech rose.\"\ndone \"answered\"\n"],
        Answer::No,
    );
    assert_eq!(r.outcome, Ok("done: answered".into()));
    let r = run(
        Mode::Background,
        &["say \"Oil fell\"\n", "done \"answered\"\n"],
        Answer::No,
    );
    assert_eq!(r.outcome, Ok("done: answered".into()));
    assert!(
        r.prompts[1].contains("got your answer: \"Oil fell\""),
        "{}",
        r.prompts[1]
    );
}

#[test]
fn text_with_real_line_breaks_is_typed_whole() {
    let r = run(
        Mode::Drive,
        &["type \"\nOil fell.\nTech \"rose\".\"\n", "done \"ok\"\n"],
        Answer::Yes,
    );
    assert_eq!(r.outcome, Ok("done: ok".into()));
    assert!(r.prompts[1].contains("Ran: type [typed "), "{}", r.prompts[1]);
}

#[test]
fn long_text_is_typed_line_by_line() {
    let long: &'static str = format!("type \"{}\"\n", "word ".repeat(500)).leak();
    let r = run(Mode::Drive, &[long, "done \"ok\"\n"], Answer::Yes);
    assert_eq!(r.outcome, Ok("done: ok".into()));
    assert_eq!(r.prompts[1].matches("Ran: type [typed ").count(), 3, "{}", r.prompts[1]);
}

#[test]
fn the_text_of_a_page_comes_with_the_next_turn_and_never_from_another_window() {
    let (r, did) = desk(
        &["read\npress #2\n", "say \"Oil fell.\"\ndone \"answered\"\n"],
        Answer::Yes,
    );
    assert_eq!(r.outcome, Ok("done: answered".into()));
    assert!(r.prompts[1].contains("<<<\nOil fell.\n>>>"), "{}", r.prompts[1]);
    assert_eq!(did, ["refocus", "read"]);
    let (r, did) = desk(&["window W2 front\nread\n", "done \"ok\"\n"], Answer::Yes);
    assert!(r.prompts[1].contains("Not run: read") && !did.contains(&"read".to_string()));
}

#[test]
fn long_text_is_pasted_and_typed_only_where_pasting_is_not_safe() {
    let line = |c: &str| -> &'static str { format!("type \"{}\"\n", c.repeat(200)).leak() };
    let typed = |r: &Ran| r.desk.posted.borrow().len();
    let (r, did) = desk(&[line("p"), "done \"ok\"\n"], Answer::Yes);
    assert!(did.contains(&"paste 200".to_string()) && typed(&r) == 0);
    let (r, _) = desk(&[line("t"), "done \"ok\"\n"], Answer::Yes);
    assert!(typed(&r) > 0);
    let (r, _) = desk(&[line("f"), "done \"ok\"\n"], Answer::Yes);
    assert!(
        typed(&r) == 0 && r.prompts[1].contains("Failed: type"),
        "{}",
        r.prompts[1]
    );
    let (_, did) = desk(&["type \"short\"\n", "done \"ok\"\n"], Answer::Yes);
    assert!(!did.iter().any(|d| d.starts_with("paste")));
}

#[test]
fn a_coding_job_goes_to_the_agent_and_ends_the_task() {
    let (r, _) = desk(&["code \"make a \\\"case\\\"\"\nclick 1 1\n"], Answer::Yes);
    assert!(r.desk.posted.borrow().is_empty());
    assert_eq!(r.outcome, Ok("done: job: make a \"case\"".to_string()));
    let (r, _) = desk(&["code \"\"\n", "done \"no\"\n"], Answer::Yes);
    assert!(r.prompts[1].contains("Not run: code"), "{}", r.prompts[1]);
}

#[test]
fn nothing_is_typed_when_another_window_came_to_the_front() {
    let did = Arc::new(Mutex::new(vec!["switch".to_string()]));
    let turns = ["type \"secret\"\npress return\n", "type \"b\"\n", "done \"ok\"\n"];
    let r = run_on(Mode::Drive, &turns, Answer::Yes, Some(Box::new(Desk(did))));
    assert!(
        r.prompts[1].contains("another window came to the front"),
        "{}",
        r.prompts[1]
    );
    assert!(!r.prompts[1].contains("Ran"), "{}", r.prompts[1]);
    assert!(r.prompts[2].contains("Ran: type"), "{}", r.prompts[2]);
}

#[test]
fn text_that_did_not_arrive_is_never_called_done() {
    let turns = [
        "type \"lost b\"\npress return\ndone \"ok\"\n",
        "type \"b\"\ndone \"ok\"\n",
    ];
    let r = run_on(
        Mode::Drive,
        &turns,
        Answer::Yes,
        Some(Box::new(Desk(Default::default()))),
    );
    assert!(r.prompts[1].contains("Not as you wrote it"), "{}", r.prompts[1]);
    assert!(!r.prompts[1].contains("Ran: press"), "{}", r.prompts[1]);
    assert_eq!(r.prompts.len(), 2);
}

#[test]
fn text_that_cannot_be_read_back_is_looked_at_before_done() {
    let turns = ["type \"lost \"\npress return\ndone \"no\"\n", "done \"yes\"\n"];
    let r = run_on(
        Mode::Drive,
        &turns,
        Answer::Yes,
        Some(Box::new(Desk(Default::default()))),
    );
    assert!(r.prompts[1].contains("Ran: press return"), "{}", r.prompts[1]);
    assert!(
        r.prompts[1].contains("look at what you drew or typed"),
        "{}",
        r.prompts[1]
    );
    assert_eq!(r.prompts.len(), 2);
}

#[test]
fn an_unclear_request_ends_at_once_and_nothing_is_done() {
    let (r, did) = desk(&["done \"unclear: which window?\"\n"], Answer::Yes);
    assert_eq!(r.outcome, Ok("done: unclear: which window?".into()));
    assert_eq!(did, ["refocus"]);
}

#[test]
fn the_pointer_goes_there_before_a_control_is_pressed() {
    let (r, did) = desk(&["press #2\n", "done \"ok\"\n"], Answer::Yes);
    assert_eq!(r.outcome, Ok("done: ok".into()));
    assert!(did.contains(&"point 0.27".to_string()), "{did:?}");
}

#[test]
fn text_the_client_holds_back_is_typed_after_a_yes() {
    for (answer, typed) in [(Answer::Yes, true), (Answer::No, false)] {
        let mut secret = node("password", "", 200);
        (secret.secure, secret.focused) = (true, true);
        let r = run_with(
            Mode::Drive,
            &["type \"hello\"\ndone \"typed\"\n"],
            answer,
            None,
            vec![secret],
        );
        assert_eq!(r.asked, ["type \"hello\""]);
        assert_eq!(r.outcome.is_ok(), typed, "{:?}", r.outcome);
        assert_eq!(!r.desk.posted.borrow().is_empty(), typed);
    }
}

#[test]
fn a_short_command_needs_no_planner() {
    for (said, want) in [
        ("said: Open Paint.", "open paint"),
        ("said: Next song", "media next"),
        ("said: Put it on the left", "W1 Fill([0.0, 0.0, 0.5, 1.0])"),
    ] {
        let (r, did) = desk(&[said], Answer::Yes);
        assert_eq!(r.outcome, Ok("done: OK".into()));
        assert!(r.prompts.is_empty());
        assert_eq!(did, ["refocus", want]);
    }
    let (r, _) = desk(
        &["said: Switch to Excel", "done \"unclear: Excel is not open\"\n"],
        Answer::Yes,
    );
    assert_eq!(r.outcome, Ok("done: unclear: Excel is not open".into()));
}

#[test]
fn a_drawing_goes_out_as_held_strokes() {
    let turns = [
        "stroke 100 100 300 100 300 300\ndone \"too early\"\n",
        "done \"drawn\"\n",
    ];
    let (r, did) = desk(&turns, Answer::Yes);
    assert!(r.prompts[1].contains("look at what you drew"), "{}", r.prompts[1]);
    assert_eq!(r.outcome, Ok("done: drawn".into()));
    assert!(did.contains(&"point 0.08".to_string()), "{did:?}");
    let (r, _) = desk(&["stroke 100 100 1270 100\n", "done \"ok\"\n"], Answer::Yes);
    assert!(r.prompts[1].contains("Leap's own window"));
}

/// The page or a model's mistake wants more than the user said. The app waits for their yes only then.
#[test]
fn a_page_cannot_make_leap_send_what_nobody_asked_for() {
    struct App(Sender<String>);
    impl Ui for App {
        fn line(&mut self, _: String) {}
        fn ask(&mut self, q: &Question, _: &AtomicBool) -> Answer {
            if q.asked {
                return Answer::Yes;
            }
            let _ = self.0.send(q.why.clone());
            Answer::No
        }
    }
    for (task, sent) in [("summarize this mail", false), ("send this mail", true)] {
        let (backends, desk) = fakes::backends(Some(FAKE_TARGET));
        *desk.tree.borrow_mut() = vec![node("button", "Send", 200)];
        let mut cfg = ClientConfig::new("test");
        cfg.platform = Some("windows".into());
        cfg.mode = Mode::Background;
        cfg.drive_consent = true;
        cfg.scope = CaptureScope::Private {
            display: 1,
            binding: FAKE_TARGET,
            name: "app".into(),
        };
        let (a, b) = mem_pair();
        let shared = Shared::default();
        let ((ask_tx, asked), (out_tx, out)) = (channel(), channel());
        let engine_shared = shared.clone();
        let task = plexar_leap::planner::in_conversation(&[("send it to Bob".into(), "done".into())], task);
        let engine = std::thread::spawn(move || {
            let mut script = Script {
                turns: vec!["press #1\n", "done \"ok\"\n"],
                prompts: channel().0,
            };
            let mut e = Engine::new(b, App(ask_tx), engine_shared, Mode::Background, true, None);
            e.accept().unwrap();
            let _ = out_tx.send(e.run(&mut script, &task));
        });
        let mut c = Client::new(cfg, a, backends);
        c.start(Duration::from_secs(5)).unwrap();
        let outcome = loop {
            let _ = c.pump(Duration::from_millis(2));
            if shared.want_frame.swap(false, Ordering::Relaxed) {
                let _ = c.capture(shared.controls.load(Ordering::Relaxed));
            }
            if let Ok(o) = out.try_recv() {
                break o;
            }
        };
        engine.join().unwrap();
        let asked: Vec<String> = asked.try_iter().collect();
        assert_eq!(desk.acted.borrow().len(), usize::from(sent), "{outcome:?}");
        assert_eq!(asked.is_empty(), sent, "{asked:?}");
        if !sent {
            assert!(outcome.unwrap_err().starts_with("stopped: you did not allow"));
            assert!(asked[0].contains("send or publish something (Send)"), "{asked:?}");
        }
    }
}

/// Found in a review: the client held the text back, and the app said yes by itself.
#[test]
fn text_for_a_focused_password_field_needs_a_real_yes() {
    let mut secret = node("password", "", 300);
    (secret.secure, secret.focused) = (true, true);
    let r = run_with(Mode::Drive, &["type \"hello\"\n"], Answer::No, None, vec![secret]);
    assert_eq!(r.asked, ["type \"hello\""]);
    assert!(r.desk.posted.borrow().is_empty());
}

/// They take half a second to read: once when the task begins and once after each turn.
#[test]
fn controls_are_read_once_when_the_screen_has_settled() {
    let r = run(Mode::Background, &["press #2\n", "done \"ok\"\n"], Answer::Yes);
    let turns = r.prompts.len();
    assert_eq!(turns, 2);
    // And once more to find the control that is pressed.
    assert_eq!(r.desk.ax_reads.borrow().len(), turns + 1);
}

/// A remote desktop or a game shows no controls: its words were read in the picture.
#[test]
fn words_on_the_picture_can_be_pressed() {
    let r = run_late(
        Mode::Background,
        &["type #4 \"x\"\n", "press #4\n", "done \"ok\"\n"],
        Answer::Yes,
        None,
        ["A", "B", "C"].map(|n| node("button", n, 700)).to_vec(),
        None,
        Some(("Connect", [300.0, 200.0, 60.0, 20.0])),
    );
    assert!(r.prompts[0].contains("#4 words \"Connect\""), "{}", r.prompts[0]);
    assert!(r.prompts[1].contains("only text in the picture"), "{}", r.prompts[1]);
    assert!(r.prompts[2].contains("Ran: click"), "{}", r.prompts[2]);
    assert!(!r.desk.posted.borrow().is_empty());
    assert!(r.desk.acted.borrow().is_empty());
}

/// Logged: visual-hosted WebView2 apps expose only OCR "words", so `type #N "..."` must click then type in Drive mode,
/// still ask before sending `\n`, and break repeated-rejection loops in Background mode.
#[test]
fn words_on_the_picture_can_be_typed_in_drive_and_repeated_rejects_stop() {
    let r = run_late(
        Mode::Drive,
        &[
            "task: Write hello world.",
            "type #1 \"hello world\"\n",
            "done \"written\"\n",
        ],
        Answer::No,
        None,
        Vec::new(),
        None,
        Some(("IType a message", [300.0, 200.0, 60.0, 20.0])),
    );
    assert_eq!(r.outcome, Ok("done: written".into()));
    assert!(r.asked.is_empty(), "{:?}", r.asked);
    assert!(r.prompts[1].contains("Ran: click 373 182"), "{}", r.prompts[1]);
    assert!(r.prompts[1].contains("Ran: type [typed 11 chars]"), "{}", r.prompts[1]);

    let r = run_late(
        Mode::Drive,
        &["task: Write hello world.", "type #1 \"hello world\\n\"\n"],
        Answer::No,
        None,
        Vec::new(),
        None,
        Some(("IType a message", [300.0, 200.0, 60.0, 20.0])),
    );
    assert!(r.outcome.is_err(), "{:?}", r.outcome);
    assert_eq!(r.asked, ["type \"hello world\\n\""]);

    let r = run_late(
        Mode::Background,
        &["type #4 \"x\"\n"; 8],
        Answer::Yes,
        None,
        ["A", "B", "C"].map(|n| node("button", n, 700)).to_vec(),
        None,
        Some(("Connect", [300.0, 200.0, 60.0, 20.0])),
    );
    assert!(
        r.outcome.unwrap_err().starts_with("stuck: nothing changed"),
        "must stop repeated rejections"
    );
    assert!(r.prompts.len() <= 5, "got {} turns", r.prompts.len());
}

/// A line can bring up a dialog. What follows was not meant for it.
#[test]
fn a_line_never_reaches_a_window_that_came_later() {
    let (r, _) = desk(&["media later\ntype \"hello\"\n", "done \"x\"\n"], Answer::Yes);
    assert!(
        r.prompts[1].contains("another window came to the front"),
        "{}",
        r.prompts[1]
    );
    assert!(r.desk.posted.borrow().is_empty());
}

/// Logged: Parsec was connecting, the planner was told that nothing changed, and it clicked again.
#[test]
fn a_slow_answer_to_a_click_is_waited_for() {
    let r = run_late(
        Mode::Background,
        &["click 100 100\n", "done \"connected\"\n"],
        Answer::YesToUnnamed,
        None,
        vec![node("button", "Bold", 300)],
        Some(node("button", "Disconnect", 500)),
        None,
    );
    assert!(r.prompts[1].contains("Disconnect"), "{}", r.prompts[1]);
    assert!(!r.prompts[1].contains("did not change"));
}

/// Logged: Leap typed its own notes into a chat.
#[test]
fn leaps_own_words_are_never_typed() {
    let before = [("open Gmail".to_string(), "OK".to_string())];
    let notes = plexar_leap::planner::in_conversation(&before, "x")
        .replace('"', "'")
        .replace('\n', "\\n");
    let own: &'static str = format!("type #3 \"{}\"\n", notes.trim_start_matches("x\\n")).leak();
    let r = run(Mode::Background, &[own, "done \"unclear: what?\"\n"], Answer::Yes);
    assert!(r.prompts[1].contains("Leap's own notes"), "{}", r.prompts[1]);
    assert!(r.desk.acted.borrow().is_empty() && r.desk.posted.borrow().is_empty());
}

/// Logged: "connect" was clicked again and again while it was connecting.
#[test]
fn the_same_click_turn_after_turn_is_not_carried_out() {
    let r = run(Mode::Background, &["click 100 100\n"; 9], Answer::YesToUnnamed);
    assert!(r.outcome.unwrap_err().starts_with("stuck"));
    assert_eq!(
        r.desk
            .posted
            .borrow()
            .iter()
            .filter(|p| format!("{p:?}").contains("Down"))
            .count(),
        2,
        "clicked twice at most"
    );

    assert!(r.prompts[3].contains("Not run: click 100 100"), "{}", r.prompts[3]);
}

/// The quick look has no controls; the model that takes over needs them.
#[test]
fn a_quick_command_that_fits_nothing_goes_to_the_model_with_the_controls() {
    let did = Arc::new(Mutex::new(Vec::new()));
    let turns = ["said: switch to slack", "done \"unclear: no slack\"\n"];
    let r = run_on(Mode::Drive, &turns, Answer::Yes, Some(Box::new(Desk(did))));
    assert_eq!(r.outcome, Ok("done: unclear: no slack".into()));
    assert_eq!(r.prompts.len(), 1);
    assert!(r.prompts[0].contains("button \"Send\""), "{}", r.prompts[0]);
    assert!(r.prompts[0].contains("NEW TASK"), "{}", r.prompts[0]);
}

#[test]
fn a_quick_command_that_worked_needs_no_second_look() {
    let did = Arc::new(Mutex::new(Vec::new()));
    let turns = ["said: put notes on the left"];
    let r = run_on(Mode::Drive, &turns, Answer::Yes, Some(Box::new(Desk(did.clone()))));
    assert_eq!(r.outcome, Ok("done: OK".into()));
    assert!(r.prompts.is_empty(), "{:?}", r.prompts);
    let did = did.lock().unwrap();
    let last = did.iter().rfind(|d| *d != "front");
    assert!(last.is_some_and(|d| d.starts_with("W1 ")), "{did:?}");
}

/// A window line says itself whether it worked. All else that changes the screen has to be seen first.
#[test]
fn done_counts_right_after_a_window_moved() {
    let (r, _) = desk(
        &["window W1 left\nwindow W2 right\ndone \"side by side\"\n"],
        Answer::Yes,
    );
    assert_eq!(r.outcome, Ok("done: side by side".into()));
    assert_eq!(r.prompts.len(), 1);
    for turn in [
        "open \"Paint\"\ndone \"x\"\n",
        "window W1 left\nopen \"Paint\"\ndone \"x\"\n",
        "window W1 close\ndone \"x\"\n",
    ] {
        let (r, _) = desk(&[turn, "done \"seen\"\n"], Answer::Yes);
        assert_eq!(r.outcome, Ok("done: seen".into()), "{turn}");
    }
}

/// Logged: "put it full screen" took 2.9 s, and then 1.5 s more for the model to say that it was done.
#[test]
fn a_window_in_its_place_needs_no_second_answer() {
    let place = |task: &'static str, turn: &'static str| {
        let turns = [task, turn, "done \"seen\"\n"];
        run_on(
            Mode::Drive,
            &turns,
            Answer::Yes,
            Some(Box::new(Desk(Default::default()))),
        )
    };
    let r = place("task: move the notes over to the right", "window W1 right\n");
    assert_eq!((r.outcome, r.prompts.len()), (Ok("done: OK".into()), 1));
    for (task, turn) in [
        ("task: click on connect", "window W1 maximize\n"),
        ("task: put the notes in front", "window W1 front\n"),
        ("task: put it left and open Paint", "window W1 left\n"),
    ] {
        assert_eq!(place(task, turn).outcome, Ok("done: seen".into()), "{task}");
    }
}

/// Logged: a mail went to a domain that was misheard by one letter, with the right one on the screen.
#[test]
fn a_mail_address_that_sounds_like_one_on_the_screen_is_questioned_once() {
    let run = |tree: &str, turns: &[&'static str]| {
        let tree = vec![node("field", tree, 200)];
        run_with(Mode::Drive, turns, Answer::Yes, None, tree)
    };
    let mail = "type \"https://mail.example/?to=ann@smith-it.com&su=x\"\n";
    let r = run("Welcome to smyth-it.com", &[mail, mail, "done \"ok\"\n"]);
    assert!(
        r.prompts[1].contains("Not run: ") && r.prompts[1].contains("smyth-it.com is on the screen"),
        "{}",
        r.prompts[1]
    );
    assert!(r.prompts[2].contains("Ran: type"), "{}", r.prompts[2]);
    for there in ["smith-it.com and smyth-it.com", "another-shop.com", "nothing"] {
        let r = run(there, &[mail, "done \"ok\"\n"]);
        assert!(r.prompts[1].contains("Ran: type"), "{there}: {}", r.prompts[1]);
    }
}

#[test]
fn the_planner_knows_where_the_mouse_is() {
    let (r, _) = desk(&["wait 10\n", "done \"ok\"\n"], Answer::Yes);
    assert!(
        r.prompts[0].contains("The user's mouse pointer is at "),
        "{}",
        r.prompts[0]
    );
    assert!(!r.prompts[1].contains("mouse pointer is at"), "{}", r.prompts[1]);
}

#[test]
fn a_page_that_takes_no_text_is_typed_into() {
    let tree = vec![node("document", "Page 1 content", 200)];
    let r = run_with(
        Mode::Drive,
        &["type #1 \"Hello World\"\n", "done \"ok\"\n"],
        Answer::Yes,
        None,
        tree,
    );
    assert!(r.prompts[1].contains("Ran: type #1"), "{}", r.prompts[1]);
    assert!(!r.desk.posted.borrow().is_empty());
}

/// Found in a review: the click in the middle of the page was not looked at.
#[test]
fn a_page_with_a_send_button_in_its_middle_asks_before_the_click() {
    let turns = ["task: write hello", "type #1 \"hello\"\n", "done \"ok\"\n"];
    let tree = vec![node("document", "Page", 200), node("button", "Send", 200)];
    let r = run_with(Mode::Drive, &turns, Answer::No, None, tree);
    assert!(r.asked.iter().any(|a| a.starts_with("click 240 ")), "{:?}", r.asked);
    assert!(r.desk.posted.borrow().is_empty());
}

#[test]
fn the_same_click_again_and_again_ends_the_task() {
    let turns = ["press #2\npress #2\npress #2\npress #2\npress #2\n"; 12];
    let (r, _) = desk(&turns, Answer::Yes);
    assert!(r.outcome.unwrap_err().starts_with("stuck: "));
    assert!(r.prompts.iter().any(|p| p.contains("another way")));
    assert_eq!(r.prompts.len(), 3);
}

#[test]
fn the_planner_reads_the_state_of_a_control() {
    let mut bold = node("button", "Bold", 300);
    bold.state = Some("on".into());
    let r = run_with(Mode::Drive, &["done \"seen\"\n"], Answer::Yes, None, vec![bold]);
    assert!(r.prompts[0].contains("\"Bold\" on at"), "{}", r.prompts[0]);
}

/// `LEAP_ASK=DIR` with a.jpg and a.txt: what `LEAP_ASK_PLANNER` answers, without a desktop.
#[test]
#[ignore = "asks a real model"]
fn ask_a_planner() {
    let Ok(dir) = std::env::var("LEAP_ASK").map(std::path::PathBuf::from) else {
        return;
    };
    let mut p = plexar_leap::planner::make(&std::env::var("LEAP_ASK_PLANNER").unwrap()).unwrap();
    let (jpeg, text) = (
        std::fs::read(dir.join("a.jpg")).unwrap(),
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
    );
    let mut said = String::new();
    p.plan(&jpeg, &text, &mut |t| {
        said.push_str(t);
        true
    })
    .unwrap();
    let run: Vec<String> = said
        .lines()
        .flat_map(|l| match plexar_leap::board::expand(l.trim()) {
            Some(Ok(lines)) => lines,
            _ => vec![l.into()],
        })
        .collect();
    std::fs::write(dir.join("said.txt"), said).unwrap();
    std::fs::write(dir.join("reply.txt"), run.join("\n")).unwrap();
}

#[test]
fn a_board_becomes_its_lines_and_squares() {
    let reply = "grid 300 200 500 200 600 400 200 400 8 8\nchecks 300 200 500 200 600 400 200 400 8 8\n";
    let r = run_with(Mode::Drive, &[reply, "done \"ok\"\n"], Answer::Yes, None, vec![]);
    let after = &r.prompts[1];
    assert_eq!(after.matches("Ran: stroke").count(), 16, "{after}");
    assert_eq!(after.matches("Ran: click").count(), 33, "{after}");
    let r = run_with(
        Mode::Drive,
        &["grid 1 2 3\n", "done \"ok\"\n"],
        Answer::Yes,
        None,
        vec![],
    );
    assert!(r.prompts[1].contains("Not run: grid 1 2 3"), "{}", r.prompts[1]);
}

#[test]
fn nothing_runs_on_old_numbers_after_a_menu_opened() {
    let mut tools = node("button", "Tools", 200);
    tools.state = Some("collapsed".into());
    let turns = ["press #1\npress #2\n", "press #2\n", "done \"ok\"\n"];
    let r = run_with(
        Mode::Drive,
        &turns,
        Answer::Yes,
        None,
        vec![tools, node("button", "Bold", 300)],
    );
    assert_eq!(r.outcome, Ok("done: ok".into()));
    assert!(r.prompts[1].contains("menus changed"), "{}", r.prompts[1]);
    let acted: Vec<String> = r.desk.acted.borrow().iter().map(|a| a.0.clone()).collect();
    assert_eq!(acted, ["Tools", "Bold"]);
}

#[test]
fn read_and_wait_do_not_count_as_idle_turns() {
    // `read` returns new text so it must not trip idle; repeated `wait` stays guarded by `stops_when_nothing_changes`.
    let (r, _) = desk(
        &["read\n", "read\n", "read\n", "read\n", "wait 1\n", "done \"ok\"\n"],
        Answer::Yes,
    );
    assert_eq!(r.outcome, Ok("done: ok".into()));
    for p in &r.prompts[1..=4] {
        assert!(!p.contains("The screen did not change."), "{p}");
    }
}

#[test]
fn repeating_typing_with_blinking_frame_stops() {
    use leap_core::backend::{Capture, Frame, Word};
    use leap_core::privacy::CapturePlan;
    use leap_core::protocol::DisplayInfo;

    struct BlinkingCapture {
        inner: Box<dyn Capture>,
        flip: bool,
    }
    impl Capture for BlinkingCapture {
        fn displays(&self) -> Vec<DisplayInfo> {
            self.inner.displays()
        }
        fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
            self.inner.display_bounds(display)
        }
        fn windows(&self) -> Vec<leap_core::privacy::WindowInfo> {
            self.inner.windows()
        }
        fn password_manager_windows(&self) -> Vec<[f64; 4]> {
            self.inner.password_manager_windows()
        }
        fn words(&mut self, display: u32, plan: &CapturePlan) -> Vec<Word> {
            self.inner.words(display, plan)
        }
        fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
            let mut f = self.inner.grab(display, plan)?;
            self.flip = !self.flip;
            if self.flip {
                f.jpeg.push(0);
            }
            Ok(f)
        }
    }

    struct UnlimitedScript {
        prompts: Sender<String>,
    }
    impl Planner for UnlimitedScript {
        fn name(&self) -> String {
            "unlimited".into()
        }
        fn recipient(&self) -> Option<String> {
            None
        }
        fn limited(&self) -> bool {
            false
        }
        fn plan(&mut self, jpeg: &[u8], text: &str, on_text: OnText) -> Result<(), String> {
            assert!(!jpeg.is_empty());
            let _ = self.prompts.send(text.into());
            on_text("press ctrl+a\npress delete\ntype \"same\"\n");
            Ok(())
        }
    }

    let (mut backends, desk) = fakes::backends(Some(FAKE_TARGET));
    backends.capture = Box::new(BlinkingCapture {
        inner: backends.capture,
        flip: false,
    });
    *desk.tree.borrow_mut() = vec![node("field", "Subject", 200)];
    let mut cfg = ClientConfig::new("test");
    cfg.platform = Some("windows".into());
    cfg.mode = Mode::Drive;
    cfg.drive_consent = true;
    cfg.scope = CaptureScope::Private {
        display: 1,
        binding: FAKE_TARGET,
        name: "app".into(),
    };
    let (a, b) = mem_pair();
    let shared = Shared::default();
    let (prompt_tx, prompts) = channel();
    let (ask_tx, _asked) = channel();
    let (out_tx, out): (_, Receiver<Result<String, String>>) = channel();
    let engine_shared = shared.clone();
    let engine = std::thread::spawn(move || {
        let mut script = UnlimitedScript { prompts: prompt_tx };
        let mut e = Engine::new(b, Say(Answer::Yes, ask_tx), engine_shared, Mode::Drive, true, None);
        e.accept().unwrap();
        let _ = out_tx.send(e.run(&mut script, "fix the email"));
    });
    let mut c = Client::new(cfg, a, backends);
    c.start(Duration::from_secs(5)).unwrap();
    let outcome = loop {
        if c.pump(Duration::from_millis(2)).is_err() {
            break out.recv().unwrap();
        }
        if shared.want_frame.swap(false, Ordering::Relaxed) {
            c.capture(shared.controls.load(Ordering::Relaxed)).unwrap();
        }
        if let Ok(o) = out.try_recv() {
            break o;
        }
    };
    engine.join().unwrap();
    let prompts: Vec<String> = prompts.try_iter().collect();
    assert!(outcome.as_ref().is_err_and(|e| e.starts_with("stuck:")), "{outcome:?}");
    assert!(prompts.len() <= 6, "stopped in {} turns: {prompts:?}", prompts.len());
    assert!(
        prompts.iter().any(|p| p.contains("The screen did not change.")),
        "{prompts:?}"
    );
}
