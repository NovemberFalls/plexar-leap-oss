//! What somebody says becomes steps while they still talk: the planner's model splits the words, and each step starts as
//! soon as the next one has begun, because only then it is complete and not taken back.

use serde_json::json;

/// What the model is told. Tried on Qwen4 35B: 0.3 to 0.6 s.
pub const RULES: &str = r#"You split what a person says to Leap, a voice assistant that works their computer, into steps. You do not answer and do not do anything yourself. The words come from speech recognition while the person may still be talking.

Write the steps that are not started yet, in the order they must happen, one per line, nothing else. When there is nothing left, write only: none

- One step per thing they want: "open Chrome and put it on the right" is two steps. A step is what they want, not how it is done: never write single clicks or keys, never add a step they did not ask for.
- Keep every name, number and wish. Say in each step which app or website it is about, when they said it or it is clear: "write hello world in Word", not "write hello world". Words like "it" or "there" that are about something before this request stay as they are.
- Copy a mail address exactly as they said it, and never make one up from a name: "to Ann Lee at example.com" stays as it is.
- Finding something out and then writing it somewhere is one step: "write the highs and lows of QQQ for the last week in Excel". So is composing and sending one message, with everything they said about it.
- A question, a game or a thing to build is one step, in their own words.
- "On the right", "at the top" or "where it says Ana" can also tell WHERE to look: "on the right hand side go to the computers and click on Ana" is one step: in the window on the right, click on Ana under computers. Only when they want a window placed it is: put Chrome on the right.
- Going, scrolling or moving the mouse to something that they then want clicked is part of that click: "move the mouse down and click connect where it says Ana" is one step: click connect where it says Ana
- Use these forms when they fit, with the plain name of the app:
  minimize all windows
  open Chrome        (also for relaunch, start, bring up, bring back, bring to the front)
  close Word         (one app per line)
  put Chrome on the right        (also left, top, bottom; for halves, split screen, side by side)
  maximize Chrome
  minimize Chrome
- They correct themselves: "open Word, no, Excel" is only: open Excel. When something already started turns out wrong, the next step puts it right.
- Leave out politeness, false starts and remarks that ask for nothing. Fix words that were clearly misheard. If you cannot tell what they want, write their words unchanged as one step.
- While the person is still talking, write every step so far, and for the unfinished end of what they said a last line with what is there: "open Chrome and I want you to" is: open Chrome, then a line with: I want you to
- "Already started" steps are being done: never write them again, also not in other words.

Example, heard: "Can you close Word and then I want Chrome and Spotify side by side, and play some jazz"
close Word
put Chrome on the left
put Spotify on the right
play jazz in Spotify"#;

/// These wait until the person has finished: the rest of the sentence may change them, and they cannot be undone.
const FINAL: &[&str] = &[
    "send",
    "delete",
    "remove",
    "buy",
    "order",
    "pay",
    "book",
    "post",
    "submit",
    "publish",
    "reply",
    "email",
    "share",
    "empty",
    "erase",
    "uninstall",
    "install",
    "shut",
    "restart",
    "log",
    "sign",
    "cancel",
    "transfer",
    "accept",
    "call",
];

fn plain(text: &str) -> String {
    let words: Vec<String> = (text.split(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    words.join(" ")
}

/// One command without a second one behind it: nothing to split.
pub fn single(said: &str) -> bool {
    let words = plain(said);
    let count = words.split(' ').count();
    crate::quick::parse(said).is_some()
        || (count <= 12
            && !words.split(' ').any(|w| matches!(w, "and" | "then" | "also" | "after"))
            && !said
                .trim_end_matches(['.', '!', '?', ' '])
                .contains(['.', '!', '?', ',', ';']))
}

/// Commands that each need no model, so splitting them does not either: "Open Chrome and put it on the right."
pub fn simple(said: &str) -> Option<Vec<String>> {
    let mut parts = vec![said.to_string()];
    for end in [". ", "! ", "? ", "; ", " and then ", " then ", " and ", ", "] {
        parts = (parts.iter().flat_map(|p| p.split(end)))
            .map(|p| p.trim_matches([' ', ',']).to_string())
            .collect();
    }
    (parts.len() > 1 && parts.iter().all(|p| crate::quick::parse(p).is_some())).then_some(parts)
}

/// All that is asked is to give windows their place.
pub fn places(said: &str) -> bool {
    let words = plain(said);
    let rest = ["and ", "then ", "now ", "please "]
        .iter()
        .fold(words.as_str(), |w, first| w.strip_prefix(first).unwrap_or(w));
    let verbs = [
        "put", "move", "snap", "make", "maximize", "minimize", "restore", "center",
    ];
    // `plain` has no commas or full stops, which part one request from the next.
    let one = !said
        .trim_end_matches(['.', '!', '?', ' '])
        .contains(['.', '!', '?', ',', ';']);
    let verb = rest.split(' ').next().unwrap_or("");
    let wheres = [
        "left",
        "right",
        "top",
        "bottom",
        "center",
        "middle",
        "half",
        "side",
        "corner",
        "screen",
        "fullscreen",
        "display",
        "monitor",
        "bigger",
        "smaller",
        "larger",
        "wider",
        "taller",
    ];
    // "Put these prices in Excel" is not about a window, and "make this video full screen" is about a part of one.
    let inside = ["video", "movie", "player", "picture", "image", "photo", "text", "font"];
    let window = !matches!(verb, "put" | "move" | "snap" | "make") || rest.split(' ').any(|w| wheres.contains(&w));
    one && single(rest) && verbs.contains(&verb) && window && !rest.split(' ').any(|w| inside.contains(&w))
}

/// `new`, said just after `before`, is still the same request: people pause in the middle of a sentence.
pub fn goes_on(before: &str, new: &str) -> bool {
    let first = |text: &str| plain(text).split(' ').next().unwrap_or("").to_string();
    let last = plain(before).rsplit(' ').next().unwrap_or("").to_string();
    [
        "and", "then", "also", "or", "but", "with", "to", "for", "in", "on", "into", "at", "from", "of", "after",
        "until", "so", "because", "which", "that", "no", "actually", "sorry",
    ]
    .contains(&first(new).as_str())
        || [
            "and", "then", "the", "a", "an", "to", "with", "or", "in", "on", "my", "of", "for", "from",
        ]
        .contains(&last.as_str())
}

/// A name in what was said that no step has: the model left something out.
pub fn lost(said: &str, steps: &[String]) -> bool {
    let steps = plain(&steps.join(" "));
    let mut begins = true;
    said.split_whitespace().any(|w| {
        let first = std::mem::replace(&mut begins, w.ends_with(['.', '!', '?']));
        let word = w.trim_matches(|c: char| !c.is_alphanumeric());
        !first
            && word.len() > 2
            && word.starts_with(char::is_uppercase)
            && !w.contains(['\'', '\u{2019}'])
            // "Google Chrome" is Chrome.
            && !matches!(word, "Google" | "Microsoft")
            && !steps.contains(&plain(word))
    })
}

/// The steps of one thing somebody is saying.
#[derive(Default)]
pub struct Steps {
    started: Vec<String>,
}

impl Steps {
    pub fn any(&self) -> bool {
        !self.started.is_empty()
    }

    /// This started without the model.
    pub fn begun(&mut self, step: &str) {
        self.started.push(step.into());
    }

    pub fn question(&self, said: &str, over: bool) -> String {
        let mut text = format!("Heard so far: {}\nAlready started:", json!(said));
        for s in &self.started {
            text.push_str(&format!("\n- {s}"));
        }
        if self.started.is_empty() {
            text.push_str(" nothing");
        }
        text.push_str(if over {
            "\nThe person has finished."
        } else {
            "\nThe person is still talking."
        });
        text
    }

    /// The steps in the model's reply that can start now, in order.
    pub fn take(&mut self, reply: &str, over: bool) -> Vec<String> {
        let mut steps: Vec<&str> = reply
            .lines()
            .map(|l| l.trim().trim_start_matches(['-', '*', ' ']).trim())
            .filter(|l| !plain(l).is_empty() && plain(l) != "none")
            .collect();
        if !over {
            steps.pop(); // they may still be saying it
        }
        let mut now = Vec::new();
        for step in steps {
            let words = plain(step);
            if self.started.iter().any(|s| plain(s) == words) {
                continue;
            }
            if !over && words.split(' ').any(|w| FINAL.contains(&w)) {
                break;
            }
            self.started.push(step.into());
            now.push(step.to_string());
        }
        now
    }
}

/// Before the user's own words; the step in front of it was written by a model.
pub(crate) const PART_OF: &str = "This is one step of what the user said: ";
pub(crate) const OTHERS: &str = ". The other steps are done separately, before and after";

/// One step for the planner that drives, with what it is a part of.
pub fn part(step: &str, said: &str) -> String {
    format!(
        "{}\n{PART_OF}{}{OTHERS} \
         this one: do only this step, then write done.",
        json!(step),
        json!(said)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_starts_when_the_next_one_has_begun() {
        let mut s = Steps::default();
        assert_eq!(s.take("minimize all windows\n", false), Vec::<String>::new());
        assert_eq!(
            s.take("minimize all windows\nopen Chrome", false),
            ["minimize all windows"]
        );
        assert!(
            s.question("x", false)
                .contains("- minimize all windows\nThe person is still")
        );
        assert_eq!(
            s.take("Minimize all windows.\nopen Chrome\nput Chrome on the right", false),
            ["open Chrome"]
        );
        assert_eq!(
            s.take("put Chrome on the right\n- write hello in Word", true),
            ["put Chrome on the right", "write hello in Word"]
        );
        assert_eq!(s.take("none", true), Vec::<String>::new());
    }

    #[test]
    fn what_cannot_be_undone_waits_for_the_end() {
        let mut s = Steps::default();
        let all = "open Gmail\nsend Ann a mail that I am late\nopen Spotify\nplay jazz";
        assert_eq!(s.take(all, false), ["open Gmail"]);
        assert_eq!(s.take(all, true).len(), 3);
    }

    /// What the splitter gets to see, and when, while somebody says a long request. Needs the voices and the speech model.
    #[test]
    #[ignore = "needs the models: cargo test --release steps::tests::long -- --ignored --nocapture"]
    fn long_speech_is_heard_whole() {
        use crate::voice::{Engine, Long, RATE, engine_dir};
        let mut mouth = crate::speaker::Speaker::load().unwrap();
        let model = std::env::var_os("LEAP_VOICE_MODEL").expect("set LEAP_VOICE_MODEL");
        let mut ears = Engine::load(&engine_dir(), std::path::Path::new(&model)).unwrap();
        for said in [
            "Minimize all my windows and then relaunch Chrome and split screen Chrome towards the right half of the \
             monitor. And then I want you to open up Word and then split that over to the left side of the monitor. And I \
             want you to write Hello World.",
            "Alright, can you please close both Chrome and Word? And then I want you to bring Chrome back to the \
             foreground. I want you to go to Yahoo Finance and I want you to look up the stock called QQQ. And once you \
             look up that stock, I want you to give me some charting on it and then open up Excel, a blank sheet of Excel, \
             and put in some information there for the last week with regards to the highs, the lows, and all that stuff.",
        ] {
            let mut all = Vec::new();
            for part in crate::speaker::parts(said) {
                all.extend(mouth.say("am_michael", &part).unwrap());
            }
            let sound: Vec<f32> = (0..all.len() * 2 / 3).map(|i| all[i * 3 / 2]).collect();
            println!("\n{:.1} s", sound.len() as f32 / RATE as f32);
            let mut long = Long::default();
            let mut at = RATE * 3 / 2;
            while at < sound.len() {
                let t = std::time::Instant::now();
                let text = long.text(&sound[..at], &mut |s| ears.text(s)).unwrap();
                let took = t.elapsed().as_secs_f32();
                println!("  {:.1} s (+{took:.2}): {text}", at as f32 / RATE as f32);
                at += ((took * 2.0).max(0.7) * RATE as f32) as usize;
            }
            let text = long.text(&sound, &mut |s| ears.text(s)).unwrap();
            println!("  END: {text}");
            for word in ["Chrome", "Word"] {
                assert!(text.contains(word));
            }
        }
    }

    #[test]
    fn simple_commands_are_split_without_a_model() {
        let parts = |s: &str| simple(s).unwrap_or_default().join("|");
        assert_eq!(
            parts("Open Chrome and put it on the right."),
            "Open Chrome|put it on the right."
        );
        assert_eq!(
            parts("Minimize all my windows, and then open up Word. Make it full screen."),
            "Minimize all my windows|open up Word|Make it full screen."
        );
        for not in [
            "Open Chrome.",
            "Open Chrome and use my work profile.",
            "Close Word and Excel.",
            "Open Word and write scroll down.",
        ] {
            assert_eq!(simple(not), None, "{not}");
        }
        assert!(places("and put the computers on the right"));
        assert!(!places("click on connect on the right"));
        assert!(!places("Put these prices in Excel"));
        assert!(!places("Move this email to Archive"));
        assert!(!places("Make this video full screen"));
        assert!(places("Make this window bigger"));
        assert!(!lost("Please open Google Chrome", &["open Chrome".to_string()]));
        assert!(!places("put Chrome on the left and open Gmail"));
        assert!(!places("Put Chrome on the left. Open Gmail."));
    }

    /// Logged: one sentence with two pauses came as three requests, and the last had no place left in it.
    #[test]
    fn a_sentence_goes_on_after_a_pause() {
        for (before, new) in [
            ("Open Chrome.", "And put it on the right."),
            ("Go to the computers", "on the right hand side"),
            ("Click connect where it says the", "Living room."),
            ("Open Word.", "No, Excel."),
        ] {
            assert!(goes_on(before, new), "{before} / {new}");
        }
        assert!(!goes_on("Open Chrome.", "Close Word."));
        assert!(!goes_on("Open Chrome.", "What time is it?"));
    }

    #[test]
    fn a_name_the_steps_lost_is_noticed() {
        let steps = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let said = "Open Chrome and use Work Profile. Then go to Gmail.";
        assert!(lost(said, &steps(&["open Chrome", "go to Gmail"])));
        assert!(!lost(
            said,
            &steps(&["open Chrome with the work profile", "go to Gmail"])
        ));
        assert!(!lost("Please open it. I'll wait, I think.", &steps(&["open it"])));
    }

    #[test]
    fn only_requests_with_parts_are_split() {
        for said in [
            "Open Chrome.",
            "Put it on the left, please.",
            "Play the aim trainer.",
            "What is on this page?",
        ] {
            assert!(single(said), "{said}");
        }
        for said in [
            "Open Chrome and go to the news.",
            "Close Word. Open Excel.",
            "Open Word, write a letter to my landlord",
        ] {
            assert!(!single(said), "{said}");
        }
    }
}
