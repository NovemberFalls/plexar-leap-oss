//! The Plexar Leap app: a thin bar that listens for a task. The work happens in the
//! `plexar_leap` crate, on a thread of its own.
#![windows_subsystem = "windows"]

mod install;
mod update;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use leap_core::consent::{Gate, default_path};
use leap_core::protocol::Mode;
use plexar_leap::agent::{self, Agent};
use plexar_leap::engine::{Answer, Question, Ui};
use plexar_leap::errors::{self, Noted, Record};
use plexar_leap::keys;
use plexar_leap::owner::{self, Voices};
use plexar_leap::planner::{self, Planner};
use plexar_leap::quick::{self, First};
use plexar_leap::remind;
use plexar_leap::run::{Job, run};
use plexar_leap::voice::{self, Heard};
use serde_json::{Value, json};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

/// (planner, name, who pays, the key it needs)
const PLANNERS: &[(&str, &str, &str, Option<&str>)] = &[
    (
        "claude",
        "Claude",
        "Your Claude plan. Needs Claude Code, signed in",
        None,
    ),
    ("chatgpt", "ChatGPT", "Your ChatGPT plan. Needs Codex, signed in", None),
    ("plexar", "Plexar", "Your Plexar key", Some("PLEXAR_API_KEY")),
    (
        "openai",
        "OpenAI key",
        "OpenAI bills your key for every step",
        Some("OPENAI_API_KEY"),
    ),
    (
        "anthropic",
        "Anthropic key",
        "Anthropic bills your key for every step",
        Some("ANTHROPIC_API_KEY"),
    ),
];

enum Do {
    /// Start the planner early, so the first task does not wait for it.
    Warm,
    /// A request, and the value of `stops` when it was made.
    Task(String, usize),
    /// A coding agent finished: the job and how it ended.
    Made(String, String),
}

struct Leap {
    /// The user agreed to who receives the screen: Leap may listen.
    ready: AtomicBool,
    /// Always listening, instead of only while the key or button is held.
    always: AtomicBool,
    /// In a conversation: with `always`, what is said is for Leap.
    awake: AtomicBool,
    /// The microphone button is held.
    held: AtomicBool,
    work: Sender<Do>,
    stop: Arc<AtomicBool>,
    /// Requests not finished yet.
    jobs: AtomicUsize,
    /// How often the user stopped: requests made before that are dropped.
    stops: AtomicUsize,
    /// A coding agent is working.
    coding: AtomicBool,
    /// The coding agent the user chose. Empty: the first one found.
    maker: Mutex<String>,
    /// The job that waits for an agent to be installed.
    wanted: Mutex<Option<String>>,
    installing: AtomicBool,
    /// It has to stop.
    halt: Arc<AtomicBool>,
    planner: Mutex<String>,
    /// Read answers aloud.
    aloud: AtomicBool,
    /// Leap talks until then at the latest: it must not listen to itself.
    talks: Mutex<Option<Instant>>,
    /// The user is teaching Leap their voice.
    learning: AtomicBool,
    /// Show how Leap works when it starts.
    guide: AtomicBool,
    /// Text is being typed or read in the bar's own cards.
    open: Mutex<Option<Instant>>,
    last: errors::Last,
    /// The chart beside the screen. Null: none.
    panel: Mutex<Value>,
    /// An error was just logged without a word: the next thing said is why.
    remark: Mutex<Option<(Instant, String)>>,
}

impl Leap {
    fn talks(&self) -> bool {
        lock(&self.talks).is_some_and(|until| Instant::now() < until)
    }

    fn busy(&self) -> bool {
        self.jobs.load(Ordering::SeqCst) > 0
    }

    /// An update would interrupt something.
    fn in_use(&self) -> bool {
        // A card left open, such as the first question, must not hold updates back.
        let reading = lock(&self.open).is_some_and(|since| since.elapsed() < READING);
        reading
            || self.busy()
            || [&self.awake, &self.held, &self.coding, &self.installing]
                .iter()
                .any(|f| f.load(Ordering::SeqCst))
    }

    /// Keep what happened with the last request. Ok: what to say about it.
    fn log_error(&self, remark: &str) -> Result<&'static str, String> {
        let dir = errors::folder().ok_or("no home folder")?;
        let before = lock(&self.remark).take();
        let id = before.map_or_else(errors::id, |(_, id)| id);
        errors::save(&dir, &id, remark, &lock(&self.last))?;
        if !remark.is_empty() {
            return Ok("Error logged. Thank you");
        }
        *lock(&self.remark) = Some((Instant::now(), id));
        Ok("Error logged. What went wrong?")
    }

    /// What was said is about an error. None: it is not.
    fn about_error(&self, said: &str, listening: bool) -> Option<Result<&'static str, String>> {
        let waiting = lock(&self.remark).as_ref().is_some_and(|r| r.0.elapsed() < REMARK);
        if !waiting {
            *lock(&self.remark) = None;
        }
        let remark = match voice::report(said) {
            Some(r) if listening => r,
            _ if waiting && said.chars().any(char::is_alphanumeric) => said.trim(),
            _ => return None,
        };
        Some(self.log_error(remark))
    }

    /// The user said stop: that is also for the coding agent.
    fn halt(&self) {
        self.halt.store(true, Ordering::SeqCst);
        self.stop();
    }

    fn stop(&self) {
        self.stops.fetch_add(1, Ordering::SeqCst);
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// How long an open card counts as being read.
const READING: Duration = Duration::from_secs(10 * 60);

/// How long after "log error" the next words are the reason.
const REMARK: Duration = Duration::from_secs(20);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn settings() -> Option<PathBuf> {
    Some(default_path()?.with_file_name("settings.json"))
}

fn saved() -> Value {
    let text = settings().and_then(|p| std::fs::read_to_string(p).ok());
    text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(leap: &Leap) -> Result<(), String> {
    let Some(path) = settings() else { return Ok(()) };
    let _ = std::fs::create_dir_all(path.parent().unwrap_or(&path));
    let on = |f: &AtomicBool| f.load(Ordering::SeqCst);
    let v = json!({ "planner": *lock(&leap.planner), "always": on(&leap.always), "guide": on(&leap.guide), "aloud": on(&leap.aloud), "maker": *lock(&leap.maker) });
    std::fs::write(&path, v.to_string()).map_err(|e| format!("could not save the choice: {e}"))
}

fn saved_planner() -> Option<String> {
    let v = saved();
    let p = v["planner"].as_str()?;
    PLANNERS.iter().any(|k| k.0 == p).then(|| p.to_string())
}

/// The user already agreed to send the screen to this recipient.
fn agreed(to: &[String]) -> bool {
    Gate::new(default_path(), false, Box::new(|_| None))
        .check(to, &mut |_| {})
        .is_ok()
}

fn recipient(planner: &str) -> Result<Vec<String>, String> {
    Ok(planner::make(planner)?.recipient().into_iter().collect())
}

#[tauri::command]
fn state(leap: State<Leap>) -> Value {
    let now = lock(&leap.planner).clone();
    let to = recipient(&now);
    let agreed = to.as_ref().is_ok_and(|t| agreed(t));
    leap.ready.store(agreed, Ordering::SeqCst);
    json!({
        "always": leap.always.load(Ordering::SeqCst),
        "awake": leap.awake.load(Ordering::SeqCst),
        "guide": leap.guide.load(Ordering::SeqCst),
        "voice": owner::known(),
        // Learning a voice and coding agents are for Windows only for now.
        "windows": cfg!(windows),
        "aloud": leap.aloud.load(Ordering::SeqCst),
        "version": env!("CARGO_PKG_VERSION"),
        "planner": now,
        "planners": PLANNERS.iter().map(|(id, name, pays, key)| json!({
            "id": id, "name": name, "pays": pays, "key": key.is_some(),
            "page": key.and_then(page).is_some(),
            "ready": key.is_none_or(|k| keys::get(k).is_some()),
        })).collect::<Vec<_>>(),
        "agreed": agreed,
        "maker": *lock(&leap.maker),
        "makers": Agent::ALL.iter().filter(|a| a.ready()).map(|a| a.name()).collect::<Vec<_>>(),
        "harness": agent::harness().is_some(),
        "plexar": keys::get("PLEXAR_API_KEY").is_some(),
        // null: the planner cannot start yet, e.g. its key is missing.
        "recipient": to.ok().map(|t| t.join(", ")),
    })
}

/// Where a person makes a key.
fn page(key: &str) -> Option<&'static str> {
    Some(match key {
        "PLEXAR_API_KEY" => "https://llm.plexar.tech",
        "OPENAI_API_KEY" => "https://platform.openai.com/api-keys",
        "ANTHROPIC_API_KEY" => "https://platform.claude.com/settings/keys",
        _ => return None,
    })
}

/// Only fixed pages and Leap's own folder.
fn explore(what: &std::ffi::OsStr) -> Result<(), String> {
    let opener = if cfg!(windows) { "explorer.exe" } else { "xdg-open" };
    let done = std::process::Command::new(opener).arg(what).spawn();
    done.map(drop).map_err(|e| format!("could not open it: {e}"))
}

#[tauri::command]
fn get_key(planner: String) -> Result<(), String> {
    let p = PLANNERS.iter().find(|p| p.0 == planner).ok_or("no such planner")?;
    explore(p.3.and_then(page).ok_or("it needs no key")?.as_ref())
}

#[tauri::command]
fn show_errors() -> Result<(), String> {
    let dir = errors::folder().ok_or("no home folder")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    explore(dir.as_os_str())
}

#[tauri::command]
fn show_notes() -> Result<(), String> {
    explore(plexar_leap::notes::folder()?.as_os_str())
}

#[tauri::command]
fn guide(show: bool, leap: State<Leap>) -> Result<(), String> {
    leap.guide.store(show, Ordering::SeqCst);
    save(&leap)
}

#[tauri::command]
fn aloud(on: bool, leap: State<Leap>) -> Result<(), String> {
    leap.aloud.store(on, Ordering::SeqCst);
    save(&leap)
}

/// Begin or stop learning the user's voice.
#[tauri::command]
fn learn(on: bool, leap: State<Leap>) {
    leap.learning.store(on, Ordering::SeqCst);
}

#[tauri::command]
fn forget_voice() -> Result<(), String> {
    owner::forget()
}

/// The bar reads something aloud, for `seconds` at most. 0: it is done.
#[tauri::command]
fn talks(seconds: u32, leap: State<Leap>) {
    *lock(&leap.talks) = (seconds > 0).then(|| Instant::now() + Duration::from_secs(seconds.min(180).into()));
}

/// A card is open in the bar.
#[tauri::command]
fn reading(on: bool, leap: State<Leap>) {
    *lock(&leap.open) = on.then(Instant::now);
}

/// Not on the main thread: it asks the planner's server whether the key works.
#[tauri::command(async)]
fn choose(planner: String, key: Option<String>, leap: State<Leap>) -> Result<(), String> {
    let (_, _, _, needs) = PLANNERS.iter().find(|p| p.0 == planner).ok_or("no such planner")?;
    try_key(&planner, needs.zip(key.filter(|k| !k.trim().is_empty())))?;
    *lock(&leap.planner) = planner;
    save(&leap)?;
    let _ = leap.work.send(Do::Warm);
    Ok(())
}

/// Keep a new key only when the planner works with it.
fn try_key(planner: &str, new: Option<(&'static str, String)>) -> Result<(), String> {
    let old = new.as_ref().and_then(|(name, _)| keys::stored(name));
    if let Some((name, key)) = &new {
        keys::save(name, key)?;
    }
    // Says what is missing or wrong.
    if let Err(e) = planner::make(planner).and_then(|mut p| p.check()) {
        match (new, old) {
            (Some((name, _)), Some(old)) => keys::save(name, &old)?,
            (Some((name, _)), None) => keys::remove(name),
            _ => {}
        }
        return Err(e);
    }
    Ok(())
}

#[tauri::command]
fn agree(leap: State<Leap>) -> Result<(), String> {
    let to = recipient(&lock(&leap.planner).clone())?;
    Gate::new(default_path(), true, Box::new(|_| None)).check(&to, &mut |_| {})
}

#[tauri::command]
fn always(on: bool, leap: State<Leap>) -> Result<(), String> {
    leap.always.store(on, Ordering::SeqCst);
    leap.awake.store(false, Ordering::SeqCst);
    save(&leap)
}

#[tauri::command]
fn hold(on: bool, leap: State<Leap>) {
    leap.held.store(on, Ordering::SeqCst);
}

fn start(task: String, leap: &Leap) -> Result<(), String> {
    let to = recipient(&lock(&leap.planner).clone())?;
    if !agreed(&to) {
        return Err("Agree first to who receives your screen.".into());
    }
    leap.jobs.fetch_add(1, Ordering::SeqCst);
    leap.work
        .send(Do::Task(task, leap.stops.load(Ordering::SeqCst)))
        .map_err(|_| "Leap has stopped. Start it again.".into())
}

#[tauri::command]
fn stop(leap: State<Leap>) {
    leap.halt();
}

/// The page is this tall now. The window stays where it is and grows downward.
#[tauri::command]
fn fit(height: f64, window: WebviewWindow) -> Result<(), String> {
    let (width, most) = if window.label() == "panel" {
        let screen = window.current_monitor().ok().flatten();
        let room = screen.map(|m| f64::from(m.work_area().size.height) / m.scale_factor());
        (PANEL, room.unwrap_or(700.0) - 76.0)
    } else {
        (WIDTH, 640.0)
    };
    window
        .set_size(LogicalSize::new(width, height.clamp(32.0, most)))
        .map_err(|e| e.to_string())
}

/// What the panel shows, asked for by its page when it starts.
#[tauri::command]
fn panel(leap: State<Leap>) -> Value {
    lock(&leap.panel).clone()
}

#[tauri::command(async)]
fn close_panel(app: AppHandle) -> Result<(), String> {
    show_panel(&app, Value::Null)
}

/// Show a chart beside what the user is reading, without taking the keyboard from it.
fn show_panel(app: &AppHandle, what: Value) -> Result<(), String> {
    let close = what.is_null();
    lock(&app.state::<Leap>().panel).clone_from(&what);
    let say = |e: tauri::Error| e.to_string();
    if let Some(w) = app.get_webview_window("panel") {
        if close {
            return w.hide().map_err(say);
        }
        app.emit_to("panel", "panel", what).map_err(say)?;
        return w.show().map_err(say);
    }
    if close {
        return Ok(());
    }
    let w = WebviewWindowBuilder::new(app, "panel", WebviewUrl::App("panel.html".into()))
        .title("Plexar Leap chart")
        .inner_size(PANEL, 420.0)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        .visible(false)
        .build()
        .map_err(say)?;
    // The display the bar is on, at its right edge.
    let bar = app.get_webview_window("main").ok_or("no window")?;
    if let Some(m) = bar.current_monitor().map_err(say)? {
        let (area, scale) = (m.work_area(), m.scale_factor());
        let gap = |v: f64| (v * scale) as i32;
        let left = area.position.x + area.size.width as i32 - gap(PANEL + 12.0);
        w.set_position(PhysicalPosition::new(left, area.position.y + gap(64.0)))
            .map_err(say)?;
        // On a small screen the panel would cover the answer in the bar.
        let at = bar.outer_position().map_err(say)?;
        if at.x + gap(WIDTH) > left {
            let x = (left - gap(WIDTH + 8.0)).max(area.position.x);
            bar.set_position(PhysicalPosition::new(x, at.y)).map_err(say)?;
        }
    }
    w.show().map_err(say)
}

/// Stop the task first, so no key or mouse button stays down.
#[tauri::command]
fn quit(app: AppHandle, leap: State<Leap>) {
    leap.halt();
    std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(2);
        let leap = app.state::<Leap>();
        while (leap.busy() || leap.coding.load(Ordering::SeqCst)) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        app.exit(0);
    });
}

/// The speech engine, after getting its model if it is not here yet.
fn engine(tell: &dyn Fn(Value)) -> Result<voice::Engine, String> {
    if !voice::have_model() {
        tell(json!({ "get": 0 }));
        let mut shown = 0;
        voice::download(&mut |got| {
            let part = got * 100 / voice::MODEL_SIZE;
            if part != shown {
                shown = part;
                tell(json!({ "get": part }));
            }
            true
        })?;
    }
    tell(json!({ "load": true }));
    voice::Engine::load(&voice::engine_dir(), &voice::model_path().ok_or("no home folder")?)
}

/// Listens for as long as the app runs.
fn ears(app: &AppHandle) {
    let leap = app.state::<Leap>();
    let on = |f: &AtomicBool| f.load(Ordering::SeqCst);
    let tell = |v: Value| drop(app.emit("voice", v));
    let talking = || on(&leap.held) || voice::talk_key();
    let (mut engine_now, mut mic, mut voices) = (None, None, None);
    loop {
        std::thread::sleep(Duration::from_millis(15));
        if !on(&leap.ready) {
            mic = None;
            continue;
        }
        let heard = (|| {
            if engine_now.is_none() {
                engine_now = Some(engine(&tell)?);
                tell(json!({ "idle": true }));
            }
            let Some(engine) = &mut engine_now else { return Ok(None) };
            if on(&leap.learning) {
                mic = None;
                let done = learn_voice(&leap, &mut voices, &tell);
                leap.learning.store(false, Ordering::SeqCst);
                match done {
                    Ok(true) => tell(json!({ "learned": true })),
                    Ok(false) => {}
                    Err(e) => tell(json!({ "unlearned": e })),
                }
                return Ok(None);
            }
            hear(&leap, engine, &mut mic, &mut voices, &talking, &tell)
        })();
        match heard {
            Ok(None) => {}
            Ok(Some(task)) => {
                if let Some((seconds, long, text)) = remind::parse(&task) {
                    tell(match remind::set(seconds, &text) {
                        Ok(()) => json!({ "reminder": format!("I will remind you in {long}") }),
                        Err(e) => json!({ "error": e }),
                    });
                    continue;
                }
                tell(json!({ "task": task }));
                if let Err(e) = start(task, &leap) {
                    tell(json!({ "error": e }));
                }
            }
            Err(e) => {
                mic = None;
                tell(json!({ "error": format!("{e}. Hold right Ctrl to try again") }));
                // Try again when the user does, not in a loop.
                while talking() {
                    std::thread::sleep(Duration::from_millis(15));
                }
                while !talking() {
                    std::thread::sleep(Duration::from_millis(15));
                }
            }
        }
    }
}

/// The user reads a few sentences. False: they stopped.
fn learn_voice(leap: &Leap, voices: &mut Option<Voices>, tell: &dyn Fn(Value)) -> Result<bool, String> {
    let voices = match voices {
        Some(v) => v,
        None => voices.insert(Voices::new()?),
    };
    let mut clips = Vec::new();
    for (i, line) in owner::LINES.iter().enumerate() {
        tell(json!({ "teach": line, "part": format!("{} of {}", i + 1, owner::LINES.len()) }));
        let mut clip = Vec::new();
        let said = voice::Mic::open()?.next(
            &|| leap.learning.load(Ordering::SeqCst),
            &mut |l| tell(json!({ "level": l })),
            &mut |sound| {
                clip = sound.to_vec();
                Ok(String::new())
            },
            &|_| false,
        )?;
        if said.is_none() {
            return Ok(false);
        }
        clips.push(clip);
    }
    voices.learn(&clips)?;
    Ok(true)
}

/// One request, if somebody made one.
fn hear(
    leap: &Leap,
    engine: &mut voice::Engine,
    mic: &mut Option<voice::Mic>,
    voices: &mut Option<Voices>,
    talking: &dyn Fn() -> bool,
    tell: &dyn Fn(Value),
) -> Result<Option<String>, String> {
    let on = |f: &AtomicBool| f.load(Ordering::SeqCst);
    let mut level = |l: f32| tell(json!({ "level": l }));
    if leap.talks() {
        *mic = None;
        if talking() {
            *lock(&leap.talks) = None;
            tell(json!({ "hush": true }));
        }
        return Ok(None);
    }
    if on(&leap.always) {
        let mic = match mic {
            Some(m) => m,
            None => mic.insert(voice::Mic::open()?),
        };
        let awake = on(&leap.awake);
        let mut heard = Vec::new();
        let Some(said) = mic.next(
            &|| on(&leap.always) && on(&leap.ready) && !leap.talks() && !on(&leap.learning),
            &mut level,
            &mut |sound| {
                heard = sound.to_vec();
                engine.text(sound)
            },
            &|said| voice::whole(said, awake),
        )?
        else {
            tell(json!({ "idle": true }));
            return Ok(None);
        };
        // Anybody may stop it.
        if owner::known() && !voice::is_stop(&said) {
            let voices = match voices {
                Some(v) => v,
                None => voices.insert(Voices::new()?),
            };
            if !voices.is_owner(&heard)? {
                if voice::converse(&said, awake) != Heard::Nothing {
                    tell(json!({ "stranger": true }));
                }
                return Ok(None);
            }
        }
        let listening = matches!(voice::converse(&said, awake), Heard::Report(_));
        if let Some(done) = leap.about_error(&said, listening) {
            tell(json!({ "logged": done? }));
            return Ok(None);
        }
        if (leap.busy() || on(&leap.coding)) && voice::is_stop(&said) {
            leap.halt();
            return Ok(None);
        }
        let turn = |awake: bool| {
            leap.awake.store(awake, Ordering::SeqCst);
            tell(json!({ "awake": awake }));
        };
        // A request made while Leap works is done after that.
        return Ok(match voice::converse(&said, on(&leap.awake)) {
            Heard::Nothing | Heard::Report(_) => None,
            Heard::Task(task) => Some(task.into()),
            Heard::Wake(task) => {
                turn(true);
                task.map(String::from)
            }
            Heard::Sleep => {
                turn(false);
                None
            }
        });
    }
    *mic = None; // the microphone is off until someone holds the key
    if !talking() || leap.busy() {
        return Ok(None);
    }
    let begun = Instant::now();
    let shortcut = std::cell::Cell::new(false);
    let held = || {
        shortcut.set(shortcut.get() || (!on(&leap.held) && voice::typing()));
        talking() && !shortcut.get()
    };
    tell(json!({ "listen": true }));
    let sound = voice::Mic::open()?.while_held(&held, &mut level)?;
    let short = begun.elapsed() < Duration::from_millis(350);
    if short || shortcut.get() {
        while talking() {
            std::thread::sleep(Duration::from_millis(15));
        }
        tell(json!({ "idle": true }));
        return Ok(None);
    }
    tell(json!({ "think": true }));
    let said = engine.text(&sound)?;
    if let Some(done) = leap.about_error(&said, true) {
        tell(json!({ "logged": done? }));
        return Ok(None);
    }
    match voice::request(&said) {
        Some(task) => Ok(Some(task.into())),
        None => {
            tell(json!({ "nothing": true }));
            Ok(None)
        }
    }
}

/// As in `tauri.conf.json`.
const WIDTH: f64 = 480.0;
/// The chart panel.
const PANEL: f64 = 520.0;

struct Bar(AppHandle);

impl Ui for Bar {
    fn line(&mut self, text: String) {
        lock(&self.0.state::<Leap>().last).shown.push(text.clone());
        let _ = self.0.emit("line", text.trim());
    }

    /// The app acts on its own: the user stops it, it does not ask.
    fn ask(&mut self, _: &Question, stop: &AtomicBool) -> Answer {
        if stop.load(Ordering::Relaxed) {
            Answer::No
        } else {
            Answer::Yes
        }
    }

    fn panel(&mut self, panel: Value) {
        if let Err(e) = show_panel(&self.0, panel) {
            self.line(format!("  failed  chart ({e})"));
        }
    }

    fn code(&mut self, job: &str) -> Result<String, String> {
        if let Some(said) = make(&self.0, job)? {
            return Ok(said);
        }
        *lock(&self.0.state::<Leap>().wanted) = Some(job.into());
        let _ = self.0.emit("offer", ());
        Ok("To make things, Leap needs a coding agent".into())
    }
}

/// Give a job to a coding agent, which goes on by itself. None: there is no agent.
fn make(app: &AppHandle, job: &str) -> Result<Option<String>, String> {
    if !cfg!(windows) {
        // Nothing keeps an agent inside its folder there yet.
        return Err("making things with a coding agent works on Windows only for now".into());
    }
    let leap = app.state::<Leap>();
    let Some(who) = Agent::pick(&lock(&leap.maker)) else {
        return Ok(None);
    };
    if leap.coding.swap(true, Ordering::SeqCst) {
        return Err("the coding agent is still busy with the last job".into());
    }
    let dir = match agent::root().and_then(|r| agent::folder(&r, job)) {
        Ok(dir) => dir,
        Err(e) => {
            leap.coding.store(false, Ordering::SeqCst);
            return Err(e);
        }
    };
    leap.halt.store(false, Ordering::SeqCst);
    let _ = app.emit("coding", json!({ "on": true, "who": who.name() }));
    let said = format!(
        "{} is working on it in {}. I will tell you when it is ready",
        who.name(),
        dir.display()
    );
    let (app, job) = (app.clone(), job.to_string());
    std::thread::spawn(move || {
        let leap = app.state::<Leap>();
        let done = agent::work(who, &dir, &job, &|| leap.halt.load(Ordering::SeqCst));
        leap.coding.store(false, Ordering::SeqCst);
        if done.is_ok() {
            let _ = explore(dir.as_os_str());
        }
        let text = done.unwrap_or_else(|e| format!("The coding agent: {e}"));
        let _ = leap
            .work
            .send(Do::Made(job, format!("{text} (folder: {})", dir.display())));
        let _ = app.emit(
            "coding",
            json!({ "on": false, "text": format!("{text}\n\n{}", dir.display()) }),
        );
    });
    Ok(Some(said))
}

/// The user said yes to Plexar Harness. Then do the job that was waiting for it.
#[tauri::command(async)]
fn install(key: Option<String>, app: AppHandle, leap: State<Leap>) -> Result<(), String> {
    // Before the download: without a key that works it would be for nothing.
    if let Some(key) = key.filter(|k| !k.trim().is_empty()) {
        try_key("plexar", Some(("PLEXAR_API_KEY", key)))?;
    } else if keys::get("PLEXAR_API_KEY").is_none() {
        return Err("Plexar Harness needs a Plexar key. Paste yours first".into());
    }
    if leap.installing.swap(true, Ordering::SeqCst) {
        return Err("it is being installed already".into());
    }
    let done = if agent::harness().is_some() {
        Ok(())
    } else {
        install::harness(&|part| drop(app.emit("install", part)))
    };
    leap.installing.store(false, Ordering::SeqCst);
    done?;
    if let Some(job) = lock(&leap.wanted).take()
        && let Some(said) = make(&app, &job)?
    {
        let _ = app.emit("line", said);
    }
    Ok(())
}

/// The user does not want an agent now.
#[tauri::command]
fn decline(leap: State<Leap>) {
    *lock(&leap.wanted) = None;
}

#[tauri::command]
fn maker(name: String, leap: State<Leap>) -> Result<(), String> {
    *lock(&leap.maker) = name;
    save(&leap)
}

fn work(app: &AppHandle, jobs: &Receiver<Do>) {
    #[cfg(windows)]
    let ready = leap_windows::win::init();
    #[cfg(not(windows))]
    let ready: Result<(), String> = Ok(());
    let mut current: Option<(String, Box<dyn Planner>)> = None;
    // The last requests and how they ended, so "make it bigger" has a meaning.
    let mut recent: VecDeque<(String, String)> = VecDeque::new();
    for job in jobs {
        let leap = app.state::<Leap>();
        if let Do::Made(job, end) = job {
            recent.push_back((job, end));
            if recent.len() > 6 {
                recent.pop_front();
            }
            continue;
        }
        let mut said = String::new();
        if let Do::Task(task, stops) = &job {
            // In this order, so a stop in between is not lost.
            leap.stop.store(false, Ordering::SeqCst);
            if *stops != leap.stops.load(Ordering::SeqCst) {
                let left = leap.jobs.fetch_sub(1, Ordering::SeqCst) - 1;
                let _ = app.emit(
                    "done",
                    json!({ "ok": false, "text": "stopped by you", "more": left > 0 }),
                );
                continue;
            }
            said = task.clone();
            *lock(&leap.last) = Record {
                said: said.clone(),
                before: recent.iter().cloned().collect(),
                planner: lock(&leap.planner).clone(),
                ..Default::default()
            };
            let _ = app.emit("begin", task);
        }
        let want = lock(&leap.planner).clone();
        let made = ready.clone().and_then(|()| {
            // A new key for the same planner needs a new planner too.
            if matches!(job, Do::Warm) || current.as_ref().is_none_or(|c| c.0 != want) {
                current = None;
                current = Some((want.clone(), planner::make(&want)?));
            }
            Ok(())
        });
        let planner = current.as_mut().map(|c| c.1.as_mut());
        let done = match (made, planner, job) {
            (Err(e), _, Do::Task(..)) => Err(e),
            // Said when a task needs it; nobody asked for anything yet.
            (Ok(()), Some(p), Do::Warm) => {
                let _ = p.warm();
                continue;
            }
            (Ok(()), Some(p), Do::Task(task, _)) => {
                let job = Job {
                    mode: Mode::Drive,
                    app: None,
                    fake: false,
                };
                let mut first = First::new(quick::parse(&task), p);
                let mut noted = Noted {
                    planner: &mut first,
                    last: leap.last.clone(),
                };
                let task = planner::in_conversation(&recent, &task);
                run(&job, &mut noted, Bar(app.clone()), &task, &leap.stop, &mut |_| {})
            }
            _ => continue,
        };
        let (ok, text) = match done {
            Ok(t) => (true, t.trim_start_matches("done: ").to_string()),
            Err(e) => (false, e),
        };
        if !ok && text.starts_with("stopped") {
            if text == "stopped by you" {
                leap.halt();
            }
            leap.stop(); // Esc or the user's own mouse: what waits is dropped too
        }
        lock(&leap.last).end.clone_from(&text);
        // "Write that in Notepad" is about the answer, not about how the task ended.
        let answers: Vec<String> = (lock(&leap.last).shown.iter())
            .filter_map(|l| Some(l.strip_prefix("Leap: ")?.to_string()))
            .collect();
        let ended = if answers.is_empty() {
            text.clone()
        } else {
            format!("you answered {:?}", answers.join("\n"))
        };
        recent.push_back((said, ended));
        if recent.len() > 6 {
            recent.pop_front();
        }
        let left = leap.jobs.fetch_sub(1, Ordering::SeqCst) - 1;
        let _ = app.emit("done", json!({ "ok": ok, "text": text, "more": left > 0 }));
    }
}

fn main() {
    if let Some(code) = plexar_leap::fence::started() {
        std::process::exit(code);
    }
    let (tx, rx) = channel();
    let built = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(Leap {
            guide: AtomicBool::new(saved()["guide"] != false),
            aloud: AtomicBool::new(saved()["aloud"] != false),
            talks: Mutex::new(None),
            learning: AtomicBool::new(false),
            open: Mutex::new(None),
            last: errors::Last::default(),
            panel: Mutex::default(),
            remark: Mutex::new(None),
            ready: AtomicBool::new(false),
            always: AtomicBool::new(saved()["always"] == true),
            awake: AtomicBool::new(false),
            held: AtomicBool::new(false),
            work: tx,
            stop: Arc::default(),
            jobs: AtomicUsize::new(0),
            stops: AtomicUsize::new(0),
            coding: AtomicBool::new(false),
            maker: Mutex::new(saved()["maker"].as_str().unwrap_or_default().into()),
            wanted: Mutex::new(None),
            installing: AtomicBool::new(false),
            halt: Arc::default(),
            planner: Mutex::new(
                // LEAP_PLANNER=demo runs the whole app offline, for tests.
                std::env::var("LEAP_PLANNER")
                    .ok()
                    .or_else(saved_planner)
                    .unwrap_or_else(|| "claude".into()),
            ),
        })
        .invoke_handler(tauri::generate_handler![
            state,
            choose,
            get_key,
            show_errors,
            show_notes,
            guide,
            aloud,
            talks,
            learn,
            forget_voice,
            reading,
            agree,
            install,
            decline,
            maker,
            always,
            hold,
            stop,
            fit,
            panel,
            close_panel,
            quit
        ])
        .setup(|app| {
            let w = app.get_webview_window("main").ok_or("no window")?;
            if let Some(m) = w.primary_monitor()? {
                // Linux knows the size of a window only once it is shown.
                let size = LogicalSize::new(480.0, 42.0).to_physical::<u32>(m.scale_factor());
                let area = m.work_area();
                w.set_position(PhysicalPosition::new(
                    area.position.x + (area.size.width as i32 - size.width as i32) / 2,
                    area.position.y + 8,
                ))?;
            }
            w.show()?;
            w.set_focus()?;
            let app = app.handle().clone();
            let leap = app.state::<Leap>();
            if recipient(&lock(&leap.planner)).is_ok_and(|to| agreed(&to)) {
                let _ = leap.work.send(Do::Warm);
            }
            let handle = app.clone();
            std::thread::spawn(move || work(&handle, &rx));
            let handle = app.clone();
            // The graphics start-up needs a large stack.
            std::thread::Builder::new()
                .stack_size(8 << 20)
                .spawn(move || ears(&handle))?;
            // shortcut: Linux packages do not update themselves, add it with their first release.
            if cfg!(windows) && std::env::var_os("LEAP_PLANNER").is_none() {
                let handle = app.clone();
                std::thread::spawn(move || update::keep(&handle));
            }
            Ok(())
        })
        .run(tauri::generate_context!());
    if let Err(e) = built {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
