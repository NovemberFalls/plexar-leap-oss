//! The Plexar Leap app: a thin bar that listens for a task. The work happens in the
//! `plexar_leap` crate, on a thread of its own.
#![windows_subsystem = "windows"]

mod install;
mod update;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use leap_core::consent::{Gate, default_path};
use leap_core::protocol::Mode;
use plexar_leap::agent::{self, Agent};
use plexar_leap::captions::{self, Translator};
use plexar_leap::early::Talk;
use plexar_leap::engine::{Answer, Question, Ui};
use plexar_leap::errors::{self, Noted, Record};
use plexar_leap::keys;
use plexar_leap::owner::{self, Voices};
use plexar_leap::planner::{self, Planner};
use plexar_leap::quick::{self, First};
use plexar_leap::remind;
use plexar_leap::run::{Job, rest, run, warm};
use plexar_leap::speaker::{self, Speaker};
use plexar_leap::spelling;
use plexar_leap::steps::{self, Steps};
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
    /// A request, all that was said when it is one step of that, the value of `stops` when it was made, and the number
    /// of what was said (0: by itself).
    Task(String, Option<String>, usize, usize),
    /// A coding agent finished: the job and how it ended.
    Made(String, String),
}

/// What somebody is saying, on its way to become steps.
struct Said {
    /// Another number for each time somebody speaks.
    id: usize,
    text: String,
    /// They have finished.
    over: bool,
    /// The value of `stops` when they began.
    stops: usize,
}

struct Leap {
    /// To the thread that makes steps.
    said: Sender<Said>,
    /// How often somebody spoke.
    spoke: AtomicUsize,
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
    /// A step of this (`Said::id`) failed: what comes after it is not done.
    failed: AtomicUsize,
    /// When somebody last talked to Leap, or it last worked.
    talked: Mutex<Instant>,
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
    /// A question before something with consequences: it waits, or it has this answer.
    question: Mutex<Option<Option<bool>>>,
    /// How answers come: "aloud", "show" or "ask".
    answers: Mutex<String>,
    /// An answer is shown or offered in the bar.
    answering: AtomicBool,
    /// When the last request began.
    asked_at: Mutex<Option<Instant>>,
    /// The last request ended with a question of Leap, which stands in the bar.
    asked: AtomicBool,
    /// The voice the user chose. Empty: the system's own. None: not asked yet.
    speaker: Mutex<Option<String>>,
    /// Leap's own voices, once they are here and started.
    mouth: Mutex<Option<Speaker>>,
    fetching: AtomicBool,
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
    /// The speech engine, once it is loaded.
    engine: Mutex<Option<voice::Engine>>,
    /// The language of the live subtitles. None: off.
    captions: Mutex<Option<String>>,
    /// How often the subtitles were started or stopped: an older run ends.
    turns: AtomicUsize,
    /// An error was just logged without a word: the next thing said is why.
    remark: Mutex<Option<(Instant, String)>>,
}

impl Leap {
    fn talks(&self) -> bool {
        lock(&self.talks).is_some_and(|until| Instant::now() < until)
    }

    /// Sound as text. `any`: other languages than English too.
    fn text(&self, sound: &[f32], any: bool) -> Result<String, String> {
        let mut engine = lock(&self.engine);
        let engine = engine.as_mut().ok_or("the speech engine is still loading")?;
        engine.language(if any { None } else { Some(c"en") });
        engine.text(sound)
    }

    fn wake(&self, on: bool) {
        *lock(&self.talked) = Instant::now();
        self.awake.store(on, Ordering::SeqCst);
    }

    /// Nobody talked to it for minutes: what it hears now is probably not for it.
    fn quiet(&self) -> bool {
        if self.working() {
            *lock(&self.talked) = Instant::now();
        }
        self.awake.load(Ordering::SeqCst) && lock(&self.talked).elapsed() > QUIET
    }

    /// It waits for a yes or a no.
    fn questions(&self) -> bool {
        *lock(&self.question) == Some(None)
    }

    /// False: nobody asked.
    fn reply(&self, yes: bool) -> bool {
        let mut question = lock(&self.question);
        let waits = *question == Some(None);
        if waits {
            *question = Some(Some(yes));
        }
        waits
    }

    fn busy(&self) -> bool {
        self.jobs.load(Ordering::SeqCst) > 0
    }

    /// In the middle of something that starting again would cut off.
    fn working(&self) -> bool {
        self.busy()
            || lock(&self.captions).is_some()
            || [&self.coding, &self.installing]
                .iter()
                .any(|f| f.load(Ordering::SeqCst))
    }

    /// An update would interrupt something.
    fn in_use(&self) -> bool {
        // A card left open, such as the first question, must not hold updates back.
        let reading = lock(&self.open).is_some_and(|since| since.elapsed() < READING);
        // Who always listens can stay in a conversation for days.
        let talking =
            self.awake.load(Ordering::SeqCst) && lock(&self.asked_at).is_some_and(|at| at.elapsed() < READING);
        reading || talking || self.working() || self.held.load(Ordering::SeqCst)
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

/// After so long without a word to Leap it waits for its name again.
const QUIET: Duration = Duration::from_secs(5 * 60);

/// How soon somebody goes on after a pause that ended the request.
const PAUSE: Duration = Duration::from_secs(5);

/// How long a question waits. Without an answer it is a no.
const PATIENCE: Duration = Duration::from_secs(60);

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
    let v = json!({ "planner": *lock(&leap.planner), "always": on(&leap.always), "guide": on(&leap.guide), "answers": *lock(&leap.answers), "speaker": *lock(&leap.speaker), "maker": *lock(&leap.maker) });
    std::fs::write(&path, v.to_string()).map_err(|e| format!("could not save the choice: {e}"))
}

fn saved_planner() -> Option<String> {
    let v = saved();
    let p = v["planner"].as_str()?;
    PLANNERS.iter().any(|k| k.0 == p).then(|| p.to_string())
}

const ANSWERS: [&str; 3] = ["aloud", "show", "ask"];

/// An older settings file has "aloud": false instead, which meant only showing answers.
fn saved_answers(v: &Value) -> String {
    let how = v["answers"]
        .as_str()
        .unwrap_or(if v["aloud"] == false { "show" } else { "aloud" });
    (if ANSWERS.contains(&how) { how } else { "aloud" }).into()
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
        "answers": *lock(&leap.answers),
        "speaker": *lock(&leap.speaker),
        "speakers": speaker::VOICES.iter().map(|v| v.0).collect::<Vec<_>>(),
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
async fn check_updates(app: AppHandle) -> Result<String, String> {
    update::now(app).await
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
fn answers(how: String, leap: State<Leap>) -> Result<(), String> {
    if !ANSWERS.contains(&how.as_str()) {
        return Err("no such way to answer".into());
    }
    *lock(&leap.answers) = how;
    save(&leap)
}

#[tauri::command]
fn answering(on: bool, leap: State<Leap>) {
    leap.answering.store(on, Ordering::SeqCst);
}

/// Choose who reads the answers. Empty: the system's voice.
#[tauri::command]
fn speaker(id: String, app: AppHandle, leap: State<Leap>) -> Result<(), String> {
    if !id.is_empty() && !speaker::VOICES.iter().any(|v| v.0 == id) {
        return Err("no such voice".into());
    }
    *lock(&leap.speaker) = Some(id);
    save(&leap)?;
    start_mouth(&app);
    Ok(())
}

/// Get and start Leap's own voices in the background, if the user chose one. Until then the system's voice reads.
fn start_mouth(app: &AppHandle) {
    let leap = app.state::<Leap>();
    let own = lock(&leap.speaker).as_ref().is_some_and(|s| !s.is_empty());
    if !own || lock(&leap.mouth).is_some() || leap.fetching.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let leap = app.state::<Leap>();
        let tell = |v: Value| drop(app.emit("voice", v));
        let mut shown = 0;
        let made = speaker::download(&mut |part| {
            if part != shown {
                shown = part;
                tell(json!({ "getvoice": part }));
            }
        });
        match made.and_then(|()| Speaker::load()) {
            Ok(s) => {
                *lock(&leap.mouth) = Some(s);
                if shown > 0 {
                    tell(json!({ "getvoice": null }));
                }
            }
            Err(e) => tell(json!({ "error": e })),
        }
        leap.fetching.store(false, Ordering::SeqCst);
    });
}

/// An answer in parts, to say one after the other with Leap's own voice. None: it cannot speak now.
#[tauri::command]
fn parts(text: String, leap: State<Leap>) -> Option<Vec<String>> {
    let own = lock(&leap.speaker).as_ref().is_some_and(|s| !s.is_empty());
    let here = leap.mouth.try_lock().map_or(true, |m| m.is_some());
    (own && here).then(|| speaker::parts(&text))
}

/// One part as sound: 32-bit floats, 24000 a second.
#[tauri::command(async)]
fn sound(part: String, leap: State<Leap>) -> Result<tauri::ipc::Response, String> {
    let id = lock(&leap.speaker).clone().unwrap_or_default();
    let mut mouth = lock(&leap.mouth);
    let sound = mouth.as_mut().ok_or("the voice is not here yet")?.say(&id, &part)?;
    Ok(tauri::ipc::Response::new(
        sound.iter().flat_map(|s| s.to_le_bytes()).collect::<Vec<u8>>(),
    ))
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
fn reply(yes: bool, leap: State<Leap>) {
    leap.reply(yes);
}

#[tauri::command]
fn hold(on: bool, leap: State<Leap>) {
    leap.held.store(on, Ordering::SeqCst);
}

fn start(task: String, leap: &Leap) -> Result<(), String> {
    queue(task, None, leap.stops.load(Ordering::SeqCst), 0, leap)
}

fn queue(task: String, whole: Option<String>, stops: usize, id: usize, leap: &Leap) -> Result<(), String> {
    let to = recipient(&lock(&leap.planner).clone())?;
    if !agreed(&to) {
        return Err("Agree first to who receives your screen.".into());
    }
    leap.jobs.fetch_add(1, Ordering::SeqCst);
    leap.work
        .send(Do::Task(task, whole, stops, id))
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
    if let Some(side) = what["side"].as_str() {
        return match app.get_webview_window("panel") {
            Some(w) if w.is_visible().unwrap_or(false) => place_panel(app, &w, side == "left"),
            _ => Err("no chart is shown".into()),
        };
    }
    if let Some(to) = what.get("captions") {
        return show_captions(app, to.as_str());
    }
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
    place_panel(app, &w, false)?;
    w.show().map_err(say)
}

#[tauri::command(async)]
fn stop_captions(app: AppHandle) -> Result<(), String> {
    show_captions(&app, None)
}

/// What the subtitles' page shows when it starts.
#[tauri::command]
fn captions_now(leap: State<Leap>) -> Value {
    let to = lock(&leap.captions).clone().unwrap_or_default();
    let who = recipient(&lock(&leap.planner)).unwrap_or_default().join(", ");
    json!({ "start": format!("Listening to this computer, for subtitles in {to}. The words go to {who}") })
}

/// Live subtitles in this language of what the computer plays. None: stop.
fn show_captions(app: &AppHandle, to: Option<&str>) -> Result<(), String> {
    let say = |e: tauri::Error| e.to_string();
    let leap = app.state::<Leap>();
    let planner = to.map(|_| planner::make(&lock(&leap.planner))).transpose()?;
    let turn = leap.turns.fetch_add(1, Ordering::SeqCst) + 1;
    *lock(&leap.captions) = to.map(String::from);
    let window = app.get_webview_window("captions");
    let (Some(to), Some(planner)) = (to, planner) else {
        return window.map_or(Ok(()), |w| w.hide().map_err(say));
    };
    if let Some(w) = window {
        app.emit_to("captions", "captions", captions_now(app.state()))
            .map_err(say)?;
        w.show().map_err(say)?;
    } else {
        let w = WebviewWindowBuilder::new(app, "captions", WebviewUrl::App("captions.html".into()))
            .title("Plexar Leap subtitles")
            .inner_size(CAPTIONS.0, CAPTIONS.1)
            .decorations(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .focused(false)
            .visible(false)
            .build()
            .map_err(say)?;
        let bar = app.get_webview_window("main").ok_or("no window")?;
        if let Some(m) = bar.current_monitor().map_err(say)? {
            let (area, scale) = (m.work_area(), m.scale_factor());
            let size = LogicalSize::new(CAPTIONS.0, CAPTIONS.1).to_physical::<i32>(scale);
            w.set_position(PhysicalPosition::new(
                area.position.x + (area.size.width as i32 - size.width) / 2,
                area.position.y + area.size.height as i32 - size.height - (48.0 * scale) as i32,
            ))
            .map_err(say)?;
        }
        w.show().map_err(say)?;
    }
    let mut translator = Translator::new(planner, to);
    let (tx, rx) = channel::<String>();
    let handle = app.clone();
    let tell = move |v: Value| drop(handle.emit_to("captions", "captions", v));
    let told = tell.clone();
    std::thread::spawn(move || {
        while let Ok(mut heard) = rx.recv() {
            // Behind: what waits becomes one piece.
            while let Ok(more) = rx.try_recv() {
                heard = format!("{heard} {more}");
            }
            match translator.translate(&heard) {
                Ok(Some(said)) => told(json!({ "said": said, "heard": heard })),
                Ok(None) => {}
                Err(e) => told(json!({ "error": e })),
            }
        }
    });
    let app = app.clone();
    // The speech engine needs a large stack.
    (std::thread::Builder::new().stack_size(8 << 20))
        .spawn(move || {
            let leap = app.state::<Leap>();
            let on = || leap.turns.load(Ordering::SeqCst) == turn;
            // Asked for while Leap still starts.
            while on() && lock(&leap.engine).is_none() {
                std::thread::sleep(Duration::from_millis(200));
            }
            let done = captions::follow(&on, &|| leap.talks(), &|sound| leap.text(sound, true), &mut |heard| {
                drop(tx.send(heard))
            });
            if let Err(e) = done {
                tell(json!({ "error": e }));
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// At the left or right edge of the display the bar is on.
fn place_panel(app: &AppHandle, w: &WebviewWindow, left: bool) -> Result<(), String> {
    let say = |e: tauri::Error| e.to_string();
    let bar = app.get_webview_window("main").ok_or("no window")?;
    if let Some(m) = bar.current_monitor().map_err(say)? {
        let (area, scale) = (m.work_area(), m.scale_factor());
        let gap = |v: f64| (v * scale) as i32;
        let end = area.position.x + area.size.width as i32;
        let x = if left {
            area.position.x + gap(12.0)
        } else {
            end - gap(PANEL + 12.0)
        };
        w.set_position(PhysicalPosition::new(x, area.position.y + gap(64.0)))
            .map_err(say)?;
        // On a small screen the panel would cover the answer in the bar.
        let at = bar.outer_position().map_err(say)?;
        if at.x + gap(WIDTH) > x && at.x < x + gap(PANEL) {
            let x = if left {
                (x + gap(PANEL + 8.0)).min(end - gap(WIDTH))
            } else {
                (x - gap(WIDTH + 8.0)).max(area.position.x)
            };
            bar.set_position(PhysicalPosition::new(x, at.y)).map_err(say)?;
        }
    }
    Ok(())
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

/// Starts what was asked for: a reminder, or work for the planner.
fn begin(task: String, whole: Option<String>, stops: usize, id: usize, leap: &Leap, tell: &dyn Fn(Value)) {
    if let Some((seconds, long, text)) = remind::parse(&task) {
        return tell(match remind::set(seconds, &text) {
            Ok(()) => json!({ "reminder": format!("I will remind you in {long}") }),
            Err(e) => json!({ "error": e }),
        });
    }
    if voice::is_update(&task) {
        return tell(json!({ "update": true }));
    }
    tell(json!({ "task": task }));
    if let Err(e) = queue(task, whole, stops, id, leap) {
        tell(json!({ "error": e }));
    }
}

/// Makes steps of what somebody says, also while they still talk. A thread of its own: the microphone must not wait.
fn split(app: &AppHandle, heard: &Receiver<Said>) {
    let leap = app.state::<Leap>();
    let tell = |v: Value| drop(app.emit("voice", v));
    let mut planner: Option<Box<dyn Planner>> = None;
    let (mut steps, mut id) = (Steps::default(), 0);
    // The number that all parts of a request share, what was said before a pause, and the last request with its end.
    let (mut group, mut before) = (0, None::<String>);
    let mut last = None::<(String, Instant)>;
    while let Ok(mut now) = heard.recv() {
        // Only the newest words count, but the end of a request is never skipped.
        while !now.over {
            match heard.try_recv() {
                Ok(next) => now = next,
                Err(_) => break,
            }
        }
        let stopped = || now.stops != leap.stops.load(Ordering::SeqCst);
        if stopped() {
            last = None;
            continue;
        }
        if now.id != id {
            id = now.id;
            let going = leap.failed.load(Ordering::SeqCst) != group;
            before = (last.take())
                .filter(|(said, end)| going && end.elapsed() < PAUSE && steps::goes_on(said, &now.text))
                .map(|(said, _)| said);
            if before.is_none() {
                (group, steps) = (id, Steps::default());
            }
        }
        if let Some(before) = &before {
            // A name can be spelled after the pause.
            now.text = spelling::correct(&format!("{before} {}", now.text));
        }
        if now.over {
            last = Some((now.text.clone(), Instant::now()));
        }
        if !steps.any() && steps::single(&now.text) {
            if now.over {
                steps.begun(&now.text);
                begin(now.text, None, now.stops, group, &leap, &tell);
            }
            continue;
        }
        if now.over
            && !steps.any()
            && let Some(parts) = steps::simple(&now.text)
        {
            for step in parts {
                steps.begun(&step);
                begin(step, Some(now.text.clone()), now.stops, group, &leap, &tell);
            }
            continue;
        }
        let reply = (|| {
            if planner.is_none() {
                planner = Some(planner::make(&lock(&leap.planner).clone())?);
            }
            let p = planner.as_mut().ok_or("no planner")?;
            p.answer(steps::RULES, &steps.question(&now.text, now.over))
        })();
        if stopped() {
            continue;
        }
        match reply {
            Ok(reply) => {
                let first = !steps.any();
                let new = steps.take(&reply, now.over);
                if first && now.over && steps::lost(&now.text, &new) {
                    steps = Steps::default();
                    steps.begun(&now.text);
                    begin(now.text.clone(), None, now.stops, group, &leap, &tell);
                    continue;
                }
                if now.over && new.is_empty() && !leap.busy() {
                    tell(json!({ "idle": true }));
                }
                for step in new {
                    begin(step, Some(now.text.clone()), now.stops, group, &leap, &tell);
                }
                if now.over && !steps.any() {
                    steps.begun(&now.text);
                    begin(now.text, None, now.stops, group, &leap, &tell);
                }
            }
            Err(_) => {
                planner = None; // perhaps a new key
                if now.over {
                    let task = if steps.any() {
                        "do the rest of what the user said, after the steps already handled"
                    } else {
                        now.text.as_str()
                    };
                    begin(task.into(), Some(now.text.clone()), now.stops, group, &leap, &tell);
                }
            }
        }
    }
}

/// Listens for as long as the app runs.
fn ears(app: &AppHandle) {
    let leap = app.state::<Leap>();
    let on = |f: &AtomicBool| f.load(Ordering::SeqCst);
    let tell = |v: Value| drop(app.emit("voice", v));
    let talking = || on(&leap.held) || voice::talk_key();
    let (mut mic, mut voices) = (None, None);
    loop {
        std::thread::sleep(Duration::from_millis(15));
        if !on(&leap.ready) {
            mic = None;
            continue;
        }
        let heard = (|| {
            if lock(&leap.engine).is_none() {
                let made = engine(&tell)?;
                *lock(&leap.engine) = Some(made);
                tell(json!({ "idle": true }));
            }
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
            hear(&leap, &mut mic, &mut voices, &talking, &tell)
        })();
        match heard {
            Ok(None) => {}
            Ok(Some(task)) => {
                begin(task, None, leap.stops.load(Ordering::SeqCst), 0, &leap, &tell);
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
            &mut |_| false,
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
    mic: &mut Option<voice::Mic>,
    voices: &mut Option<Voices>,
    talking: &dyn Fn() -> bool,
    tell: &dyn Fn(Value),
) -> Result<Option<String>, String> {
    let on = |f: &AtomicBool| f.load(Ordering::SeqCst);
    let keyed = Cell::new(None::<Instant>);
    let mut level = |l: f32| {
        if talking() {
            keyed.set(Some(Instant::now()));
        }
        tell(json!({ "level": l }));
    };
    if leap.talks() {
        *mic = None;
        if talking() {
            *lock(&leap.talks) = None;
            tell(json!({ "hush": true }));
        }
        return Ok(None);
    }
    // Only the user's own server: elsewhere each look at a growing sentence would cost them.
    let splits = lock(&leap.planner).starts_with("plexar");
    let id = leap.spoke.fetch_add(1, Ordering::SeqCst) + 1;
    let stops = Cell::new(None);
    let sent = Cell::new(false);
    let to_steps = |text: &str, over: bool| {
        let stops = stops.get().unwrap_or_else(|| {
            let now = leap.stops.load(Ordering::SeqCst);
            stops.set(Some(now));
            now
        });
        sent.set(true);
        let text = text.trim().to_string();
        leap.said.send(Said { id, text, over, stops }).is_ok()
    };
    // Said to Leap about itself; that is dealt with at the end.
    let aside = |said: &str| voice::report(said).is_some() || lock(&leap.remark).is_some() || leap.questions();
    let answers = |said: &str| voice::to_yes_no(said).filter(|yes| leap.reply(*yes)).is_some();
    let halts = |said: &str| {
        let last = said
            .trim_end_matches(|c: char| !c.is_alphanumeric())
            .rsplit(['.', '!', '?'])
            .next();
        voice::is_stop(said) || (sent.get() && last.is_some_and(voice::is_stop))
    };
    let long = RefCell::new(voice::Long::default());
    let words = |sound: &[f32]| {
        let said = long.borrow_mut().text(sound, &mut |part| leap.text(part, false))?;
        Ok::<_, String>(spelling::correct(&said))
    };
    if on(&leap.always) {
        let mic = match mic {
            Some(m) => m,
            None => mic.insert(voice::Mic::open()?),
        };
        if leap.quiet() {
            leap.awake.store(false, Ordering::SeqCst);
            tell(json!({ "awake": false }));
        }
        let awake = on(&leap.awake);
        let mut heard = Vec::new();
        let voices = RefCell::new(voices);
        let mine = |sound: &[f32]| -> Result<bool, String> {
            let mut voices = voices.borrow_mut();
            let voices = match &mut *voices {
                Some(v) => v,
                none => none.insert(Voices::new()?),
            };
            voices.is_owner(sound)
        };
        let talk = RefCell::new(Talk::default());
        let begun = Cell::new(false);
        let owner = Cell::new(false);
        let Some(said) = mic.next(
            &|| on(&leap.always) && on(&leap.ready) && !leap.talks() && !on(&leap.learning) && !leap.quiet(),
            &mut level,
            &mut |sound| {
                heard = sound.to_vec();
                words(sound)
            },
            &|said| {
                let answered = leap.questions() && awake && voice::to_yes_no(said).is_some();
                answered || voice::whole(talk.borrow().rest(said), awake || begun.get())
            },
            &mut |sound| {
                let Ok(said) = words(sound) else {
                    return false;
                };
                if splits {
                    let task = match voice::converse(&said, awake) {
                        Heard::Task(t) | Heard::Wake(Some(t)) if !aside(&said) => t,
                        _ => return awake || voice::converse(&said, false) != Heard::Nothing,
                    };
                    if steps::single(task) {
                        return true;
                    }
                    owner.set(owner.get() || !owner::known() || mine(sound).unwrap_or(false));
                    return owner.get() && to_steps(task, false);
                }
                let Some(task) = talk.borrow_mut().early(&said, awake, false) else {
                    return awake || begun.get() || voice::converse(&said, false) != Heard::Nothing;
                };
                if owner::known() && !mine(sound).unwrap_or(false) {
                    return false;
                }
                begun.set(true);
                if !awake {
                    leap.wake(true);
                    tell(json!({ "awake": true }));
                }
                tell(json!({ "task": task }));
                start(task, leap).is_ok()
            },
        )?
        else {
            tell(json!({ "idle": true }));
            return Ok(None);
        };
        let said = talk.borrow().rest(&said).to_string();
        let awake = awake || begun.get();
        // Anybody may stop it.
        if owner::known() && !voice::is_stop(&said) && !mine(&heard)? {
            if voice::converse(&said, awake) != Heard::Nothing {
                tell(json!({ "stranger": true }));
            }
            return Ok(None);
        }
        let to_leap = awake || !matches!(voice::converse(&said, false), Heard::Nothing | Heard::Wake(None));
        // A yes can come from a video or somebody else in the room, so it needs the key. Anybody may say no.
        let sure = keyed.get().is_some_and(|t| t.elapsed() < Duration::from_secs(4));
        if leap.questions() && to_leap && !sure && voice::to_yes_no(&said) == Some(true) {
            tell(json!({ "sure": true }));
            return Ok(None);
        }
        if leap.questions() && to_leap && answers(&said) {
            return Ok(None);
        }
        if to_leap {
            *lock(&leap.talked) = Instant::now();
        }
        let listening = matches!(voice::converse(&said, awake), Heard::Report(_));
        if let Some(done) = leap.about_error(&said, listening) {
            tell(json!({ "logged": done? }));
            return Ok(None);
        }
        if (leap.busy() || on(&leap.coding) || sent.get()) && halts(&said) {
            leap.halt();
            return Ok(None);
        }
        let shown = on(&leap.answering) || !lock(&leap.panel).is_null();
        let answer = voice::to_answer(&said, shown, on(&leap.asked));
        if answer.is_some() && (awake || voice::converse(&said, false) != Heard::Nothing) {
            tell(json!({ "answer": answer }));
            return Ok(None);
        }
        // Without the name, a paused Leap hears nobody.
        if voice::is_thanks(&said) && (awake || voice::converse(&said, false) != Heard::Nothing) {
            tell(json!({ "thanks": true }));
            return Ok(None);
        }
        let turn = |awake: bool| {
            leap.wake(awake);
            tell(json!({ "awake": awake }));
        };
        // A request made while Leap works is done after that.
        if splits && let Heard::Task(task) | Heard::Wake(Some(task)) = voice::converse(&said, awake) {
            if !awake {
                turn(true);
            }
            to_steps(task, true);
            return Ok(None);
        }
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
    // On Linux the held key would still take over from Leap at work.
    if !talking() || (leap.busy() && !cfg!(windows)) {
        return Ok(None);
    }
    let begun = Instant::now();
    let shortcut = Cell::new(false);
    let held = || {
        shortcut.set(shortcut.get() || (!on(&leap.held) && !leap.busy() && voice::typing()));
        talking() && !shortcut.get()
    };
    tell(json!({ "listen": true }));
    let mut talk = Talk::default();
    let mut started = false;
    let sound = voice::Mic::open()?.while_held(&held, &mut level, &mut |sound| {
        // Elsewhere the held key still counts as the user taking over. Asked first: a look at the sound takes seconds
        // there, and the key is not seen to go up meanwhile.
        if !cfg!(windows) {
            return false;
        }
        let Ok(said) = words(sound) else {
            return false;
        };
        if splits {
            if let Some(task) = voice::request(&said).filter(|t| !aside(&said) && !steps::single(t)) {
                to_steps(task, false);
            }
            return true;
        }
        if let Some(task) = talk.early(&said, true, true) {
            started = true;
            return start(task, leap).is_ok();
        }
        true
    })?;
    let short = begun.elapsed() < Duration::from_millis(350);
    if short || shortcut.get() {
        while talking() {
            std::thread::sleep(Duration::from_millis(15));
        }
        tell(json!({ "idle": true }));
        return Ok(None);
    }
    tell(json!({ "think": true }));
    let said = words(&sound)?;
    let said = talk.rest(&said);
    if (started || sent.get() || leap.busy()) && halts(said) {
        leap.halt();
        return Ok(None);
    }
    if answers(said) {
        return Ok(None);
    }
    if let Some(done) = leap.about_error(said, true) {
        tell(json!({ "logged": done? }));
        return Ok(None);
    }
    let shown = on(&leap.answering) || !lock(&leap.panel).is_null();
    if let Some(what) = voice::to_answer(said, shown, on(&leap.asked)) {
        tell(json!({ "answer": what }));
        return Ok(None);
    }
    if voice::is_thanks(said) {
        tell(json!({ "thanks": true }));
        return Ok(None);
    }
    match voice::request(said) {
        Some(task) if splits => {
            to_steps(task, true);
            Ok(None)
        }
        Some(task) => Ok(Some(task.into())),
        None if started => Ok(None),
        None => {
            tell(json!({ "nothing": true }));
            Ok(None)
        }
    }
}

/// As in `tauri.conf.json`.
const WIDTH: f64 = 480.0;
/// The live subtitles.
const CAPTIONS: (f64, f64) = (860.0, 150.0);
/// The chart panel.
const PANEL: f64 = 520.0;

struct Bar(AppHandle);

impl Ui for Bar {
    fn line(&mut self, text: String) {
        lock(&self.0.state::<Leap>().last).shown.push(text.clone());
        let _ = self.0.emit("line", text.trim());
    }

    /// What the user asked for is done at once. The rest waits for their yes.
    fn ask(&mut self, q: &Question, stop: &AtomicBool) -> Answer {
        let stopped = || stop.load(Ordering::SeqCst);
        if q.asked {
            return if stopped() { Answer::No } else { Answer::Yes };
        }
        let leap = self.0.state::<Leap>();
        *lock(&leap.question) = Some(None);
        lock(&leap.last).shown.push(format!("asked: {}", q.why));
        // What a yes is for, but no password on the screen.
        let mut line: String = q.what.chars().take(200).collect();
        if q.why.contains("password") {
            line.clear();
        }
        let ask = json!({ "text": format!("Leap {}. Yes or no?", q.why), "line": line });
        let _ = self.0.emit("ask", ask);
        let until = Instant::now() + PATIENCE;
        while leap.questions() && !stopped() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(30));
        }
        let yes = lock(&leap.question).take().flatten() == Some(true) && !stopped();
        let _ = self.0.emit("asked", ());
        if yes { Answer::Yes } else { Answer::No }
    }

    fn panel(&mut self, panel: Value) {
        if let Err(e) = show_panel(&self.0, panel) {
            self.line(format!("  failed  chart ({e})"));
        }
    }

    fn chart(&self) -> Option<String> {
        let leap = self.0.state::<Leap>();
        let panel = lock(&leap.panel);
        // For a stock the note begins with the company's name.
        let note: String = panel["note"].as_str().unwrap_or("").chars().take(40).collect();
        Some(format!("{}, {note}", panel["title"].as_str()?))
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
            if recent.len() > 12 {
                recent.pop_front();
            }
            continue;
        }
        let mut said = String::new();
        let mut group = 0;
        if let Do::Task(task, _, stops, id) = &job {
            group = *id;
            // In this order, so a stop in between is not lost.
            leap.stop.store(false, Ordering::SeqCst);
            if *stops != leap.stops.load(Ordering::SeqCst) {
                let left = leap.jobs.fetch_sub(1, Ordering::SeqCst) - 1;
                if left == 0 {
                    rest();
                }
                let _ = app.emit(
                    "done",
                    json!({ "ok": false, "text": "stopped by you", "more": left > 0 }),
                );
                continue;
            }
            if group > 0 && leap.failed.load(Ordering::SeqCst) == group {
                // It would act on what the failed step should have left.
                recent.push_back((task.clone(), "not done, because a step before it failed".into()));
                let left = leap.jobs.fetch_sub(1, Ordering::SeqCst) - 1;
                if left == 0 {
                    rest();
                }
                let end = lock(&leap.last).end.clone();
                let _ = app.emit("done", json!({ "ok": false, "text": end, "more": left > 0 }));
                continue;
            }
            said = task.clone();
            leap.asked.store(false, Ordering::SeqCst);
            *lock(&leap.asked_at) = Some(Instant::now());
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
                warm();
                let _ = p.warm();
                continue;
            }
            (Ok(()), Some(p), Do::Task(task, whole, ..)) => {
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
                let task = whole.map_or(json!(task).to_string(), |w| steps::part(&task, &w));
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
        if !ok || text.starts_with("unclear") {
            leap.failed.store(group, Ordering::SeqCst);
        }
        lock(&leap.last).end.clone_from(&text);
        leap.asked.store(text.starts_with("unclear"), Ordering::SeqCst);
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
        if recent.len() > 12 {
            recent.pop_front();
        }
        let left = leap.jobs.fetch_sub(1, Ordering::SeqCst) - 1;
        let _ = app.emit("done", json!({ "ok": ok, "text": text, "more": left > 0 }));
        if left == 0 {
            rest();
        }
    }
}

/// Before anything else uses it: libX11 before 1.8 (Ubuntu 22.04) ends the app when a second window opens otherwise.
#[cfg(target_os = "linux")]
fn init_x11() {
    #[link(name = "X11")]
    unsafe extern "C" {
        fn XInitThreads() -> std::ffi::c_int;
    }
    // SAFETY: takes nothing, and is the first call into the library.
    unsafe { XInitThreads() };
}

fn main() {
    #[cfg(target_os = "linux")]
    init_x11();
    if let Some(code) = plexar_leap::fence::started() {
        std::process::exit(code);
    }
    let (tx, rx) = channel();
    let (to_split, heard) = channel();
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
            answers: Mutex::new(saved_answers(&saved())),
            answering: AtomicBool::new(false),
            asked: AtomicBool::new(false),
            question: Mutex::new(None),
            asked_at: Mutex::new(None),
            speaker: Mutex::new(saved()["speaker"].as_str().map(String::from)),
            mouth: Mutex::new(None),
            fetching: AtomicBool::new(false),
            talks: Mutex::new(None),
            learning: AtomicBool::new(false),
            open: Mutex::new(None),
            last: errors::Last::default(),
            panel: Mutex::default(),
            engine: Mutex::new(None),
            captions: Mutex::new(None),
            turns: AtomicUsize::new(0),
            remark: Mutex::new(None),
            ready: AtomicBool::new(false),
            always: AtomicBool::new(saved()["always"] == true),
            awake: AtomicBool::new(false),
            held: AtomicBool::new(false),
            work: tx,
            said: to_split,
            spoke: AtomicUsize::new(0),
            stop: Arc::default(),
            jobs: AtomicUsize::new(0),
            stops: AtomicUsize::new(0),
            failed: AtomicUsize::new(0),
            talked: Mutex::new(Instant::now()),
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
            check_updates,
            show_errors,
            show_notes,
            guide,
            answers,
            answering,
            speaker,
            parts,
            sound,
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
            reply,
            fit,
            panel,
            close_panel,
            stop_captions,
            captions_now,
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
            start_mouth(&app);
            let handle = app.clone();
            std::thread::spawn(move || work(&handle, &rx));
            #[cfg(windows)]
            leap_windows::win::monitor::hide_talk_key();
            let handle = app.clone();
            std::thread::spawn(move || split(&handle, &heard));
            let handle = app.clone();
            // The graphics start-up needs a large stack.
            std::thread::Builder::new()
                .stack_size(8 << 20)
                .spawn(move || ears(&handle))?;
            // On Linux the system updates Leap: see linux/postinst.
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
