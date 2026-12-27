//! On the real desktop, by hand: `cargo test -p plexar-leap --test live -- --ignored --nocapture`.
//! Scripted, so no screenshot leaves the computer. It uses Character Map.
#![cfg(windows)]

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use leap_core::protocol::Mode;
use plexar_leap::desktop::{Desktop, Do, View, WinDesktop};
use plexar_leap::engine::{Answer, Question, Ui};
use plexar_leap::planner::{OnText, Planner};
use plexar_leap::run::{Job, run};

struct Script(u32);

impl Planner for Script {
    fn name(&self) -> String {
        "script".into()
    }
    fn recipient(&self) -> Option<String> {
        None
    }
    fn plan(&mut self, _: &[u8], text: &str, on_text: OnText) -> Result<(), String> {
        // Only what is about the test app: other windows are the user's.
        for l in text
            .lines()
            .filter(|l| l.contains("charmap") || l.contains("Ran:") || l.contains("Failed:"))
        {
            println!("    sees: {l}");
        }
        let id = text
            .lines()
            .find(|l| l.contains(" charmap "))
            .and_then(|l| l.split(' ').next())
            .unwrap_or("W0")
            .to_string();
        let field = text
            .lines()
            .find(|l| l.contains(" field ") && l.contains("haracters to copy"))
            .and_then(|l| l.split(' ').next())
            .unwrap_or("#0")
            .to_string();
        self.0 += 1;
        let reply = match self.0 {
            1 => "open \"Character Map\"\n".into(),
            2 => format!("window {id} left\nwindow {id} move 300 200\nwindow {id} display 2\n"),
            // It is on another display now, and so is the screenshot.
            3 => format!("window {id} display 1\n"),
            4 => format!("press {field}\ntype \"leap\"\n"),
            5 => format!("window {id} close\n"),
            _ => "done \"finished\"\n".into(),
        };
        on_text(&reply);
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

#[test]
#[ignore = "uses the real desktop"]
fn opens_moves_types_and_closes() {
    leap_windows::win::init().unwrap();
    let job = Job {
        mode: Mode::Drive,
        app: None,
        fake: false,
    };
    let stop = Arc::new(AtomicBool::new(false));
    let done = run(&job, &mut Script(0), Yes, "test", &stop, &mut |n| println!("{n}"));
    assert_eq!(done, Ok("done: finished".into()));
    assert!(
        !WinDesktop::default()
            .windows(View::default())
            .iter()
            .any(|w| w.app == "charmap")
    );
}

/// Types into a page that swallows every q, and calls it done at once.
struct Swallowed(u32);

impl Planner for Swallowed {
    fn name(&self) -> String {
        "script".into()
    }
    fn recipient(&self) -> Option<String> {
        None
    }
    fn plan(&mut self, _: &[u8], text: &str, on_text: OnText) -> Result<(), String> {
        for l in text.lines().filter(|l| l.contains("Not ")) {
            println!("    sees: {l}");
        }
        let open: Vec<&str> = text.lines().filter(|l| l.starts_with('W')).collect();
        let page = open.iter().position(|l| l.contains("LeapReadback"));
        self.0 += 1;
        let reply = match (self.0, page) {
            (1, Some(i)) => format!("window {} maximize\n", open[i].split(' ').next().unwrap()),
            // Never type into a window of the user.
            (2, Some(0)) => {
                // The page fills the screen, and so does its field.
                let size = text
                    .lines()
                    .find_map(|l| l.strip_prefix("Screenshot: ")?.split_once(','));
                let (w, h) = size.and_then(|s| s.0.split_once('x')).unwrap();
                let half = |n: &str| n.parse::<u32>().unwrap() / 2;
                format!("click {} {}\ntype \"quick fox\"\ndone \"wrong\"\n", half(w), half(h))
            }
            (3, Some(0)) if text.contains("Not as you wrote it") => "type \" and dog\"\ndone \"right\"\n".into(),
            _ => "say \"off\"\ndone \"off\"\n".into(),
        };
        on_text(&reply);
        Ok(())
    }
}

fn edge(page: &std::path::Path, dir: &std::path::Path) -> std::process::Child {
    std::process::Command::new(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe")
        .arg(format!("--app=file:///{}", page.display()).replace('\\', "/"))
        .arg(format!("--user-data-dir={}", dir.join("profile").display()))
        .args([
            "--no-first-run",
            "--disable-extensions",
            "--disable-sync",
            "--edge-skip-compat-layer-relaunch",
        ])
        .spawn()
        .unwrap()
}

#[test]
#[ignore = "uses the real desktop"]
fn text_a_page_swallows_is_noticed() {
    leap_windows::win::init().unwrap();
    let dir = std::env::temp_dir().join(format!("leap-readback-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let page = dir.join("page.html");
    let html = "<title>LeapReadback</title><textarea style='position:fixed;inset:0;width:100%;height:100%' \
        oninput=\"value=value.replace(/q/g,'')\"></textarea>";
    std::fs::write(&page, html).unwrap();
    let mut edge = edge(&page, &dir);
    std::thread::sleep(std::time::Duration::from_secs(6));
    let job = Job {
        mode: Mode::Drive,
        app: None,
        fake: false,
    };
    let stop = Arc::new(AtomicBool::new(false));
    let done = run(&job, &mut Swallowed(0), Yes, "test", &stop, &mut |n| println!("{n}"));
    let _ = edge.kill();
    let _ = edge.wait();
    assert_eq!(done, Ok("done: right".into()));
}

/// Reads Dana's message in the made-up inbox and leaves an answer unsent.
struct Mail(u32);

impl Planner for Mail {
    fn name(&self) -> String {
        "script".into()
    }
    fn recipient(&self) -> Option<String> {
        None
    }
    fn plan(&mut self, _: &[u8], text: &str, on_text: OnText) -> Result<(), String> {
        let open: Vec<&str> = text.lines().filter(|l| l.starts_with('W')).collect();
        let page = open.iter().position(|l| l.contains("Test Mail"));
        let control = |name: &str| {
            let line = text.lines().find(|l| l.starts_with('#') && l.contains(name))?;
            line.split(' ').next()
        };
        self.0 += 1;
        println!("    turn {}: test inbox at {page:?}", self.0);
        let reply = match (self.0, page) {
            (1, Some(i)) => format!("window {} maximize\n", open[i].split(' ').next().unwrap()),
            // Never press or type in a window of the user.
            (2, Some(0)) => control("Dana Reyes").map_or("done \"no Dana\"\n".into(), |n| format!("press {n}\nread\n")),
            (3, Some(0)) if text.contains("bring the September figures") => {
                control("Reply").map_or("done \"no Reply\"\n".into(), |n| format!("press {n}\n"))
            }
            (4, Some(0)) => "type \"Thursday at ten works for me.\"\n".into(),
            (5, Some(0)) if open[0].contains("[opened Dana; draft 29; sent no]") => "done \"right\"\n".into(),
            _ => format!(
                "done \"off: {}\"\n",
                page.map_or("no inbox", |i| open[i]).replace('"', "'")
            ),
        };
        on_text(&reply);
        Ok(())
    }
}

#[test]
#[ignore = "uses the real desktop"]
fn mail_is_read_and_a_draft_is_not_sent() {
    leap_windows::win::init().unwrap();
    let dir = std::env::temp_dir().join(format!("leap-mail-{}", std::process::id()));
    let page = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dev/mail-test.html");
    let page = page.canonicalize().unwrap().to_string_lossy().replace(r"\\?\", "");
    let mut edge = edge(page.as_ref(), &dir);
    std::thread::sleep(std::time::Duration::from_secs(6));
    let job = Job {
        mode: Mode::Drive,
        app: None,
        fake: false,
    };
    let stop = Arc::new(AtomicBool::new(false));
    let done = run(&job, &mut Mail(0), Yes, "test", &stop, &mut |n| println!("{n}"));
    let _ = edge.kill();
    let _ = edge.wait();
    assert_eq!(done, Ok("done: right".into()));
}

/// Two windows of one process, as with Chrome: the other one being in front
/// must not pass for success, and a minimized one must really come up.
#[test]
#[ignore = "uses the real desktop"]
fn a_minimized_window_comes_to_the_front() {
    use plexar_leap::desktop::Do;
    leap_windows::win::init().unwrap();
    let script = "Add-Type -AssemblyName System.Windows.Forms; $a,$b='LeapTestA','LeapTestB' | % { \
        $f=New-Object Windows.Forms.Form; $f.Text=$_; $f.Show(); $f }; $a.WindowState='Minimized'; \
        $b.Activate(); [Windows.Forms.Application]::Run($b)";
    let mut child = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", script])
        .spawn()
        .unwrap();
    let mut d = WinDesktop::default();
    let view = View {
        display: 1,
        region: None,
    };
    let mut found = |title: &str| {
        (0..100).find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(100));
            d.windows(view).into_iter().find(|w| w.title == title)
        })
    };
    let (a, b) = (found("LeapTestA"), found("LeapTestB"));
    let out = (|| {
        let (a, b) = (a.ok_or("no A")?, b.ok_or("no B")?);
        for what in [Do::Front, Do::Restore, Do::Maximize] {
            d.window(&a.id, &Do::Minimize, view)?;
            d.window(&b.id, &Do::Front, view)?;
            d.window(&a.id, &what, view)?;
            let first = d.windows(view).into_iter().next().ok_or("no windows")?;
            println!("{what:?}: {} up {}", first.title == a.title, first.at.is_some());
            if first.title != a.title || first.at.is_none() {
                return Err(format!("{what:?} did not bring it to the front"));
            }
        }
        Ok::<_, String>(())
    })();
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(out, Ok(()));
}

/// `LEAP_LIVE_WEB="Plexar-Studio,Next page,Previous page"`: an open app built on WebView2, a button to press and
/// the one that undoes it. Reads and presses through UI Automation; the mouse and any model stay out of it.
#[cfg(windows)]
#[test]
#[ignore]
fn buttons_inside_a_web_view_can_be_pressed() {
    use leap_core::backend::{Accessibility, AxAction};
    use leap_core::privacy::element_table;
    use leap_windows::win;

    let Ok(what) = std::env::var("LEAP_LIVE_WEB") else {
        return;
    };
    let what: Vec<&str> = what.split(',').collect();
    win::init().unwrap();
    let target = win::find_target(what[0]).unwrap();
    let mut ax = win::ax::WinAx::new(false).unwrap();
    let (region, frame) = ([0.0, 0.0, 7680.0, 4320.0], [7680, 4320]);
    let table = |ax: &mut win::ax::WinAx| element_table(&ax.tree(target, region, frame).unwrap(), target, frame);
    let (all, cut) = table(&mut ax);
    println!("{} controls and texts, cut: {cut}", all.len());
    if all.len() < 60 {
        println!("{:?}", all.iter().map(|e| (&e.role, &e.title)).collect::<Vec<_>>());
    }
    for e in all.iter().filter(|e| e.state.is_some()) {
        println!("  {} {:?} {:?}", e.role, e.title, e.state);
    }
    for name in &what[1..] {
        let (all, _) = table(&mut ax);
        let e = all
            .iter()
            .find(|e| e.title.as_deref() == Some(*name))
            .expect(name)
            .clone();
        println!("#{} {name}, enabled {:?}", e.n.unwrap(), e.enabled);
        println!("  {:?}", ax.act(target, &e, &AxAction::Press));
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

/// `LEAP_LIVE_VAULT=FILE` with Plexar Vault on screen: no controls are read, and FILE, a picture of the Vault's own
/// area, must be all black. Nothing leaves the computer.
#[test]
#[ignore = "uses the real desktop"]
fn the_vault_stays_out() {
    use leap_core::backend::{Accessibility, Capture};
    use leap_core::privacy::CapturePlan;
    use leap_windows::win;

    let Ok(file) = std::env::var("LEAP_LIVE_VAULT") else {
        return;
    };
    win::init().unwrap();
    let vaults = win::probe::password_manager_windows();
    let target = win::find_target("Plexar Vault").unwrap();
    let mut ax = win::ax::WinAx::new(false).unwrap();
    assert_eq!(ax.tree(target, [0.0, 0.0, 7680.0, 4320.0], [7680, 4320]).unwrap(), []);
    let mut capture = win::capture::WinCapture::new(None).unwrap();
    for (n, region) in vaults.iter().enumerate() {
        println!("visible part {region:?}");
        let plan = CapturePlan {
            region: *region,
            keep: None,
            windows: None,
            hide: Vec::new(),
            target_pid: None,
            hide_password_managers: true,
        };
        std::fs::write(format!("{file}{n}.jpg"), capture.grab(1, &plan).unwrap().jpeg).unwrap();
    }
    assert!(!vaults.is_empty(), "the Vault is not on screen");
}

/// Puts a marked and then an unmarked test text on the clipboard.
#[test]
#[ignore = "uses the real clipboard"]
fn a_private_clipboard_is_noticed() {
    let set = |private: bool| {
        let mark = if private {
            "$d.SetData('ExcludeClipboardContentFromMonitorProcessing', $true, [IO.MemoryStream]::new([byte[]](1,0,0,0)));"
        } else {
            ""
        };
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; $d=New-Object Windows.Forms.DataObject; $d.SetData('Text','leap test'); {mark} [Windows.Forms.Clipboard]::SetDataObject($d,$true)"
        );
        assert!(
            std::process::Command::new("powershell")
                .args(["-NoProfile", "-STA", "-Command", &script])
                .status()
                .unwrap()
                .success()
        );
        plexar_leap::floor::clipboard_is_private()
    };
    assert_eq!((set(true), set(false)), (true, false));
}

/// Uses the owner's Codex: a stop ends the job and what it started.
#[test]
#[ignore = "runs Codex"]
fn a_stop_ends_the_coding_agent() {
    use plexar_leap::agent;
    let dir = agent::folder(&std::env::temp_dir(), "leap stop test").unwrap();
    let mark = dir.join("tick.txt");
    let job = "Run this one PowerShell command and nothing else: 1..300 | % { Set-Content tick.txt $_; Start-Sleep 1 }";
    let begun = std::time::Instant::now();
    let done = agent::work(agent::Agent::Codex, &dir, job, &|| {
        mark.is_file() || begun.elapsed().as_secs() > 120
    });
    assert_eq!(done, Err("stopped by you".into()));
    assert!(mark.is_file(), "it never began");
    std::thread::sleep(std::time::Duration::from_secs(2));
    let at = std::fs::read_to_string(&mark).unwrap();
    std::thread::sleep(std::time::Duration::from_secs(4));
    assert_eq!(std::fs::read_to_string(&mark).unwrap(), at, "it still runs");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Looks only: nothing is clicked. Start `leap-fixture` first; it has almost no controls, as a remote desktop has.
#[test]
#[ignore = "uses the real desktop, with leap-fixture in front"]
fn an_app_without_controls_is_seen_alone() {
    struct Look(Vec<String>);
    impl Planner for Look {
        fn name(&self) -> String {
            "script".into()
        }
        fn recipient(&self) -> Option<String> {
            None
        }
        fn plan(&mut self, _: &[u8], text: &str, on_text: OnText) -> Result<(), String> {
            let ours = text.contains("Plexar Leap Fixture") && text.contains("It shows only the app in front");
            self.0 = (text.lines().filter(|l| ours && l.starts_with('#')))
                .map(String::from)
                .collect();
            println!("alone: {}", text.contains("It shows only"));
            on_text("done \"looked\"\n");
            Ok(())
        }
    }
    leap_windows::win::init().unwrap();
    let job = Job {
        mode: Mode::DryRun,
        app: None,
        fake: false,
    };
    let mut desktop = WinDesktop::default();
    let open = desktop.windows(View::default());
    let ours = open
        .iter()
        .find(|w| w.title == "Plexar Leap Fixture")
        .expect("start leap-fixture");
    desktop
        .window(
            &ours.id.clone(),
            &Do::Front,
            View {
                display: 1,
                region: None,
            },
        )
        .unwrap();
    let mut look = Look(Vec::new());
    let done = run(&job, &mut look, Yes, "look", &Arc::default(), &mut |n| println!("{n}"));
    println!("{done:?}\n{}", look.0.join("\n"));
    assert!(
        look.0.iter().any(|l| l.contains(" words ")),
        "is leap-fixture in front?"
    );
}
