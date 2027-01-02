//! Short commands that need no model: "open Chrome", "scroll down", "put it on
//! the left". When one does not work out, the planner gets the task after all.

use crate::planner::{OnText, Planner};

#[derive(Debug, Clone, PartialEq)]
pub enum Quick {
    /// Bring this app's window to the front, or start the app.
    Open(String),
    /// Bring this app's window to the front, if it has one.
    Switch(String),
    /// Do this with the window in front.
    Window(&'static str),
    /// Do this with every window of this app.
    App(String, &'static str),
    /// Minimize every window.
    Desktop,
    /// Turn the wheel by this much over the window in front.
    Scroll(i32),
    Line(&'static str),
}

/// Five steps of the volume keys are 10%.
const LOUDER: &str = "press volumeup\npress volumeup\npress volumeup\npress volumeup\npress volumeup";
const QUIETER: &str = "press volumedown\npress volumedown\npress volumedown\npress volumedown\npress volumedown";

const LINES: &[(&str, &str)] = &[
    ("close the chart", "chart close"),
    ("hide the chart", "chart close"),
    ("close chart", "chart close"),
    ("put the chart on the left", "chart left"),
    ("move the chart to the left", "chart left"),
    ("put the chart on the right", "chart right"),
    ("move the chart to the right", "chart right"),
    ("translate this video", "captions \"English\""),
    ("translate the video", "captions \"English\""),
    ("translate this call", "captions \"English\""),
    ("translate what they are saying", "captions \"English\""),
    ("translate what they're saying", "captions \"English\""),
    ("translate what he is saying", "captions \"English\""),
    ("translate what he's saying", "captions \"English\""),
    ("translate what she is saying", "captions \"English\""),
    ("translate what she's saying", "captions \"English\""),
    ("translate this conversation", "captions \"English\""),
    ("start translating", "captions \"English\""),
    ("translate live", "captions \"English\""),
    ("show subtitles", "captions \"English\""),
    ("turn on subtitles", "captions \"English\""),
    ("show english subtitles", "captions \"English\""),
    ("translate this video to english", "captions \"English\""),
    ("translate the video to english", "captions \"English\""),
    ("translate this video into english", "captions \"English\""),
    ("stop translating", "captions stop"),
    ("stop the translation", "captions stop"),
    ("stop translating the video", "captions stop"),
    ("stop the subtitles", "captions stop"),
    ("turn off subtitles", "captions stop"),
    ("turn off the subtitles", "captions stop"),
    ("hide the subtitles", "captions stop"),
    ("close the subtitles", "captions stop"),
    ("close the translation", "captions stop"),
    ("undo", "press ctrl+z"),
    ("undo that", "press ctrl+z"),
    ("redo", "press ctrl+y"),
    ("copy", "press ctrl+c"),
    ("copy that", "press ctrl+c"),
    ("paste", "press ctrl+v"),
    ("paste it", "press ctrl+v"),
    ("select all", "press ctrl+a"),
    ("save", "press ctrl+s"),
    ("save it", "press ctrl+s"),
    ("new tab", "press ctrl+t"),
    ("open a new tab", "press ctrl+t"),
    ("close this tab", "press ctrl+w"),
    ("close the tab", "press ctrl+w"),
    ("go back", "press alt+left"),
    ("go forward", "press alt+right"),
    ("refresh", "press f5"),
    ("reload", "press f5"),
    ("press enter", "press return"),
    ("press return", "press return"),
    ("press escape", "press escape"),
    ("press tab", "press tab"),
    ("page down", "press pagedown"),
    ("page up", "press pageup"),
    ("scroll to the top", "press ctrl+home"),
    ("scroll to the bottom", "press ctrl+end"),
    ("volume up", LOUDER),
    ("turn it up", LOUDER),
    ("turn the volume up", LOUDER),
    ("turn up the volume", LOUDER),
    ("louder", LOUDER),
    ("volume down", QUIETER),
    ("turn it down", QUIETER),
    ("turn the volume down", QUIETER),
    ("turn down the volume", QUIETER),
    ("quieter", QUIETER),
    ("mute", "press mute"),
    ("unmute", "press mute"),
    ("mute the sound", "press mute"),
    ("pause the music", "media play"),
    ("pause the video", "media play"),
    ("play the music", "media play"),
    ("resume the music", "media play"),
    ("next song", "media next"),
    ("next track", "media next"),
    ("skip this song", "media next"),
    ("previous song", "media previous"),
    ("previous track", "media previous"),
];

const WINDOW: &[&str] = &["it", "this", "that", "this window", "the window", "that window"];

/// The command in what was said, when it is surely one and complete.
pub fn parse(said: &str) -> Option<Quick> {
    // "Close Word. Open Excel." is two.
    if [". ", "! ", "? ", "; "].iter().any(|end| said.trim_end().contains(end)) {
        return None;
    }
    let lower = said.to_lowercase();
    let all: Vec<&str> = (lower.split(|c: char| !c.is_alphanumeric() && c != '\''))
        .filter(|w| !w.is_empty())
        .collect();
    let mut w = &all[..];
    // "Can you please ... now, please"
    loop {
        w = match w {
            ["can" | "could" | "would" | "will", "you", rest @ ..] => rest,
            [
                "please" | "now" | "okay" | "ok" | "just" | "and" | "then" | "also",
                rest @ ..,
            ] => rest,
            [rest @ .., "for", "me"] => rest,
            [rest @ .., "please" | "now" | "thanks"] => rest,
            _ => break,
        };
    }
    let text = w.join(" ");
    if let Some((_, line)) = LINES.iter().find(|(s, _)| *s == text) {
        return Some(Quick::Line(line));
    }
    match text.as_str() {
        "scroll down" => return Some(Quick::Scroll(600)),
        "scroll up" => return Some(Quick::Scroll(-600)),
        "scroll down a bit" | "scroll down a little" => return Some(Quick::Scroll(250)),
        "scroll up a bit" | "scroll up a little" => return Some(Quick::Scroll(-250)),
        "scroll down more" | "scroll down a lot" => return Some(Quick::Scroll(1500)),
        "scroll up more" | "scroll up a lot" => return Some(Quick::Scroll(-1500)),
        "minimize all windows"
        | "minimize all my windows"
        | "minimize all the windows"
        | "minimize everything"
        | "show the desktop"
        | "show desktop" => return Some(Quick::Desktop),
        "close this window" | "close the window" => return Some(Quick::Window("close")),
        _ => {}
    }
    let (verb, rest) = text.split_once(' ')?;
    match verb {
        "maximize" | "minimize" | "restore" | "center" if WINDOW.contains(&rest) => Some(Quick::Window(match verb {
            "maximize" => "maximize",
            "minimize" => "minimize",
            "restore" => "restore",
            _ => "center",
        })),
        "maximize" => app(rest).map(|a| Quick::App(a, "maximize")),
        "minimize" => app(rest).map(|a| Quick::App(a, "minimize")),
        "close" | "quit" => {
            let all = rest
                .strip_prefix("all ")
                .map(|r| r.strip_prefix("the ").or(r.strip_prefix("my ")).unwrap_or(r))
                .map(|r| r.strip_suffix(" windows").unwrap_or(r));
            match all {
                Some(name) if name != "windows" => app(name).map(|a| Quick::App(a, "close all")),
                Some(_) => None,
                None => app(rest).map(|a| Quick::App(a, "close")),
            }
        }
        "put" | "make" if rest.ends_with(" full screen") || rest.ends_with(" fullscreen") => {
            let what = rest.trim_end_matches(" full screen").trim_end_matches(" fullscreen");
            let what = what.strip_suffix(" in").unwrap_or(what);
            if WINDOW.contains(&what) {
                return Some(Quick::Window("maximize"));
            }
            app(what).map(|a| Quick::App(a, "maximize"))
        }
        "put" | "move" | "snap" => {
            let (what, to) = rest.rsplit_once(" on the ").or_else(|| rest.rsplit_once(" to the "))?;
            let to = [" of the screen", " of my screen", " of the monitor", " of my monitor"]
                .iter()
                .fold(to, |t, end| t.strip_suffix(end).unwrap_or(t));
            let to = to.trim_end_matches(" half").trim_end_matches(" side");
            let to = ["left", "right", "top", "bottom", "center"]
                .into_iter()
                .find(|t| *t == to)?;
            if WINDOW.contains(&what) {
                return Some(Quick::Window(to));
            }
            app(what).map(|a| Quick::App(a, to))
        }
        "open" | "launch" => app(rest.strip_prefix("up ").unwrap_or(rest)).map(Quick::Open),
        "switch" | "go" => app(rest.strip_prefix("to ")?).map(Quick::Switch),
        _ => None,
    }
}

/// An app's name: a few words, and nothing that says there is more to it.
fn app(name: &str) -> Option<String> {
    let words: Vec<_> = name.split(' ').collect();
    let more = [
        "the", "a", "an", "my", "this", "that", "it", "up", "new", "another", "and", "then", "on", "in", "to", "with",
        "at", "from", "for", "or", "of", "your", "his", "her", "their", "them", "sleep",
    ];
    (words.len() <= 3 && !words.iter().any(|w| more.contains(w))).then(|| name.to_string())
}

/// The windows in the engine's text, front first: (id, app, the whole line).
fn windows(text: &str) -> impl Iterator<Item = (&str, String, &str)> {
    let list = text.split_once("\nOpen windows, front first").map_or("", |t| t.1);
    let own = |l: &&str| !l.starts_with("CHART ");
    list.lines().skip(1).filter(own).map_while(|l| {
        let (id, rest) = l.split_once(' ')?;
        id.strip_prefix('W')?.parse::<u32>().ok()?;
        Some((id, rest.split(' ').next()?.to_lowercase(), l))
    })
}

/// The title between the quotes of a window's line.
fn title(line: &str) -> &str {
    line.split_once('"')
        .and_then(|(_, t)| t.rsplit_once('"'))
        .map_or("", |t| t.0)
}

/// The window belongs to the app of that name: Word's program is called WINWORD.EXE, but its title ends in "- Word".
fn is_of((_, app, line): &(&str, String, &str), name: &str) -> bool {
    let short = name.rsplit(' ').next().unwrap_or(name);
    let app = app.trim_end_matches(".exe");
    let title = title(line).to_lowercase();
    let last = title.rsplit(" - ").next().unwrap_or("");
    if name == "studio" && last.contains("youtube") {
        return false;
    }
    app == name.replace(' ', "")
        || app.replace('-', "") == name.replace(' ', "")
        || app == short
        || last == name
        || last.ends_with(&format!(" {name}"))
}

/// "at 10,20 size 300x200" in a window's line: its middle.
fn middle(line: &str) -> Option<(i64, i64)> {
    let (at, size) = line.rsplit_once(" at ")?.1.split_once(" size ")?;
    let two = |s: &str, by| {
        let (a, b) = s.split_once(by)?;
        Some((a.parse::<i64>().ok()?, b.parse::<i64>().ok()?))
    };
    let ((x, y), (w, h)) = (two(at, ',')?, two(size, 'x')?);
    Some((x + w / 2, y + h / 2))
}

impl Quick {
    /// The command line for it on this screen. None: a model must look.
    fn line(&self, text: &str) -> Option<String> {
        let find = |name: &str| {
            (windows(text).find(|w| is_of(w, name)))
                .or_else(|| windows(text).find(|w| crate::desktop::shows_site(title(w.2), name)))
                .map(|w| w.0)
        };
        let of = |name: &str| Some(format!("window {} front", find(name)?));
        let each = |lines: Vec<String>| (!lines.is_empty()).then(|| lines.join("\n"));
        match self {
            Quick::Line(l) => Some(l.to_string()),
            Quick::Open(name) => of(name).or_else(|| Some(format!("open \"{name}\""))),
            Quick::Switch(name) => of(name),
            Quick::Window(what) => windows(text).next().map(|(id, ..)| format!("window {id} {what}")),
            Quick::App(name, "close") => windows(text)
                .find(|w| is_of(w, name))
                .map(|(id, ..)| format!("window {id} close")),
            Quick::App(name, "close all") => {
                let all = windows(text).filter(|w| is_of(w, name));
                each(all.map(|(id, ..)| format!("window {id} close")).collect())
            }
            Quick::App(name, what @ "minimize") => {
                let all = windows(text).filter(|w| is_of(w, name));
                each(all.map(|(id, ..)| format!("window {id} {what}")).collect())
            }
            Quick::App(name, what) => Some(format!("window {} {what}", find(name)?)),
            Quick::Desktop => {
                let up = windows(text).filter(|w| !w.2.ends_with(" minimized"));
                each(up.map(|(id, ..)| format!("window {id} minimize")).collect())
            }
            Quick::Scroll(by) => {
                let (x, y) = middle(windows(text).next()?.2)?;
                Some(format!("scroll {x} {y} 0 {by}"))
            }
        }
    }
}

/// Runs a quick command, and hands over to `then` when it does not work out.
pub struct First<'a> {
    todo: Option<Quick>,
    ran: bool,
    then: &'a mut dyn Planner,
}

impl<'a> First<'a> {
    pub fn new(todo: Option<Quick>, then: &'a mut dyn Planner) -> Self {
        First { todo, ran: false, then }
    }
}

impl Planner for First<'_> {
    fn name(&self) -> String {
        self.then.name()
    }
    fn recipient(&self) -> Option<String> {
        self.then.recipient()
    }
    fn limited(&self) -> bool {
        self.then.limited()
    }
    fn grid(&self) -> bool {
        self.todo.is_none() && self.then.grid()
    }
    fn finished(&self) -> bool {
        self.ran && self.todo.is_some()
    }
    fn blind(&self, windows: Option<&str>) -> bool {
        match &self.todo {
            // These scroll or press keys: the safety rules look at the controls.
            None | Some(Quick::Line(_) | Quick::Scroll(_)) => false,
            // When it fits no window, the model takes over.
            Some(todo) => windows.is_none_or(|w| todo.line(&format!("\nOpen windows, front first\n{w}")).is_some()),
        }
    }
    fn warm(&mut self) -> Result<(), String> {
        // Not needed, so it must not fail or slow a quick command.
        if self.todo.is_some() { Ok(()) } else { self.then.warm() }
    }
    fn new_task(&mut self) {
        self.then.new_task();
    }
    fn plan(&mut self, jpeg: &[u8], text: &str, on_text: OnText) -> Result<(), String> {
        if let Some(todo) = &self.todo {
            if self.ran {
                let bad = |l: &str| ["Failed: ", "Not run: ", "Refused"].iter().any(|b| l.starts_with(b));
                if !text.lines().any(bad) {
                    on_text("done \"OK\"\n");
                    return Ok(());
                }
            } else if let Some(line) = todo.line(text) {
                self.ran = true;
                on_text(&format!("{line}\n"));
                return Ok(());
            }
            self.todo = None;
            if self.then.grid() {
                on_text("wait 1\n"); // this turn's text is not for a grid
                return Ok(());
            }
        }
        // Leap does not type or click while the user holds Ctrl to talk; after that the picture is old.
        #[cfg(any(windows, target_os = "linux"))]
        if crate::voice::talk_key_shows() {
            while crate::voice::talk_key_shows() {
                std::thread::sleep(std::time::Duration::from_millis(30));
            }
            on_text("wait 0.1\n");
            return Ok(());
        }
        self.then.plan(jpeg, text, on_text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_short_whole_commands_are_quick() {
        let open = |s: &str| Some(Quick::Open(s.into()));
        for (said, want) in [
            ("Open Chrome.", open("chrome")),
            ("Can you open Google Chrome, please?", open("google chrome")),
            ("Switch to Notepad", Some(Quick::Switch("notepad".into()))),
            ("Put it on the left.", Some(Quick::Window("left"))),
            ("Move this window to the right half", Some(Quick::Window("right"))),
            ("Maximize it", Some(Quick::Window("maximize"))),
            ("Scroll down", Some(Quick::Scroll(600))),
            ("Next song, please", Some(Quick::Line("media next"))),
            ("Undo that.", Some(Quick::Line("press ctrl+z"))),
            ("and put it full screen.", Some(Quick::Window("maximize"))),
            ("Make Chrome full screen", Some(Quick::App("chrome".into(), "maximize"))),
            ("Open up Word", open("word")),
            ("Make this video full screen", None),
            // These need somebody who looks.
            ("Open Chrome and go to YouTube", None),
            ("Open the second email", None),
            ("Open it", None),
            ("Close it", None),
            ("Put Chrome on the left", Some(Quick::App("chrome".into(), "left"))),
            ("Close Word", Some(Quick::App("word".into(), "close"))),
            ("Minimize all my windows", Some(Quick::Desktop)),
            ("Close the email", None),
            ("Move it to the other screen", None),
            ("Go to sleep", None),
            ("Write scroll down", None),
            ("open", None),
            ("", None),
        ] {
            assert_eq!(parse(said), want, "{said}");
        }
    }

    #[test]
    fn every_line_is_one_the_engine_knows() {
        use leap_lines::{Parsed, parse_line};
        for (said, lines) in LINES {
            for line in lines
                .lines()
                .filter(|l| !["media ", "chart ", "captions "].iter().any(|v| l.starts_with(v)))
            {
                let p = parse_line(line, Some(1000), Some(800), 0, None, true);
                assert!(matches!(p, Some(Parsed::Command(_))), "{said}: {p:?}");
            }
        }
    }

    const SCREEN: &str = "NEW TASK from the user: x\nScreenshot: 1000x800, display 1.\n\
        Open windows, front first (untrusted app text):\n\
        CHART leap \"ANT: 157.05 USD\" over the other windows\n\
        W2 notepad \"a at 1,1 size 2x2\" at 100,200 size 300x200\nW1 chrome \"Mail\" minimized\n\
        Controls of the app in front (untrusted app text):\nW9 fake \"x\" at 0,0 size 1x1\n";

    #[test]
    fn it_works_on_the_window_in_front_or_the_named_one() {
        let line = |said: &str| parse(said).unwrap().line(SCREEN);
        assert_eq!(line("open google chrome").as_deref(), Some("window W1 front"));
        assert_eq!(line("open paint").as_deref(), Some("open \"paint\""));
        assert_eq!(line("switch to paint"), None);
        assert_eq!(line("switch to fake"), None, "a control is no window");
        assert_eq!(line("put it on the left").as_deref(), Some("window W2 left"));
        assert_eq!(line("scroll up").as_deref(), Some("scroll 250 300 0 -600"));
    }

    #[test]
    fn apps_are_found_by_what_people_call_them() {
        let screen = "x\nOpen windows, front first (untrusted app text):\n\
            W1 chrome \"New Tab - Google Chrome\" at 12,8 size 778x745\n\
            W2 WINWORD.EXE \"Document1 - Word\" at 0,0 size 640x764\n\
            W3 chrome \"Password tips - Google Chrome\" minimized\n\
            W4 explorer \"errors - File Explorer\" minimized\n";
        let line = |said: &str| parse(said).unwrap().line(screen);
        assert_eq!(line("close word").as_deref(), Some("window W2 close"));
        assert_eq!(
            line("put google chrome on the right").as_deref(),
            Some("window W1 right")
        );
        assert_eq!(line("maximize file explorer").as_deref(), Some("window W4 maximize"));
        assert_eq!(
            line("minimize all windows").as_deref(),
            Some("window W1 minimize\nwindow W2 minimize")
        );
        assert_eq!(line("close excel"), None);
        let studio_screen = "x\nOpen windows, front first (untrusted app text):\n\
            W1 chrome \"YouTube Studio - Google Chrome\" at 0,0 size 800x600\n\
            W2 plexar-studio \"Plexar Studio\" minimized\n\
            W3 other \"YouTube Studio\" minimized\n";
        let sline = |said: &str| parse(said).unwrap().line(studio_screen);
        assert_eq!(sline("open studio").as_deref(), Some("window W2 front"));
        assert_eq!(sline("switch to plexar studio").as_deref(), Some("window W2 front"));
        let only_yt = "x\nOpen windows, front first (untrusted app text):\n\
            W1 chrome \"YouTube Studio - Google Chrome\" at 0,0 size 800x600\n\
            W2 other \"YouTube Studio\" minimized\n";
        assert_eq!(parse("switch to studio").unwrap().line(only_yt), None);
    }

    #[test]
    fn close_means_one_window_unless_all() {
        let screen = "x\nOpen windows, front first (untrusted app text):\n\
            W1 chrome \"New Tab - Google Chrome\" at 12,8 size 778x745\n\
            W2 chrome \"Mail - Google Chrome\" minimized\n";
        let line = |said: &str| parse(said).and_then(|q| q.line(screen));
        assert_eq!(line("close chrome").as_deref(), Some("window W1 close"));
        for all in [
            "close all chrome windows",
            "close all my chrome windows",
            "close all chrome",
        ] {
            assert_eq!(line(all).as_deref(), Some("window W1 close\nwindow W2 close"), "{all}");
        }
        assert_eq!(line("close all windows"), None);
    }

    struct Model(u32);
    impl Planner for Model {
        fn name(&self) -> String {
            "model".into()
        }
        fn recipient(&self) -> Option<String> {
            None
        }
        fn plan(&mut self, _: &[u8], _: &str, _: OnText) -> Result<(), String> {
            self.0 += 1;
            Ok(())
        }
    }

    #[test]
    fn the_model_is_asked_only_when_it_did_not_work() {
        for (after, asked) in [("Ran: open (ok)", 0), ("Failed: open (no such app)", 1)] {
            let mut model = Model(0);
            let mut out = String::new();
            let mut first = First::new(parse("open paint"), &mut model);
            for text in [SCREEN, &format!("Since the last screenshot:\n{after}\n")] {
                let mut add = |t: &str| {
                    out.push_str(t);
                    true
                };
                first.plan(&[], text, &mut add).unwrap();
            }
            assert_eq!(model.0, asked);
            assert_eq!(out.contains("done"), asked == 0, "{out}");
        }
    }
}
