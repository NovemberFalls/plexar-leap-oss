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
    let lower = said.to_lowercase();
    let all: Vec<&str> = (lower.split(|c: char| !c.is_alphanumeric() && c != '\''))
        .filter(|w| !w.is_empty())
        .collect();
    let mut w = &all[..];
    // "Can you please ... now, please"
    loop {
        w = match w {
            ["can" | "could" | "would" | "will", "you", rest @ ..] => rest,
            ["please" | "now" | "okay" | "ok" | "just", rest @ ..] => rest,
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
        "put" | "move" | "snap" => {
            let (what, to) = rest.rsplit_once(" on the ").or_else(|| rest.rsplit_once(" to the "))?;
            let to = to.trim_end_matches(" half").trim_end_matches(" side");
            let to = ["left", "right", "top", "bottom", "center"]
                .into_iter()
                .find(|t| *t == to)?;
            WINDOW.contains(&what).then_some(Quick::Window(to))
        }
        "open" | "launch" => app(rest).map(Quick::Open),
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
        let of = |name: &str| {
            let short = name.rsplit(' ').next().unwrap_or(name).to_string();
            let whole = name.replace(' ', "");
            windows(text)
                .find(|(_, app, _)| *app == whole || *app == short)
                .map(|(id, ..)| format!("window {id} front"))
        };
        match self {
            Quick::Line(l) => Some(l.to_string()),
            Quick::Open(name) => of(name).or_else(|| Some(format!("open \"{name}\""))),
            Quick::Switch(name) => of(name),
            Quick::Window(what) => windows(text).next().map(|(id, ..)| format!("window {id} {what}")),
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
        if crate::voice::talk_key() {
            while crate::voice::talk_key() {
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
            // These need somebody who looks.
            ("Open Chrome and go to YouTube", None),
            ("Open the second email", None),
            ("Open it", None),
            ("Close it", None),
            ("Put Chrome on the left", None),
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
