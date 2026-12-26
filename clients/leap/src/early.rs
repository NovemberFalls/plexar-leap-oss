//! Start on the first instructions while the user still talks: "open Chrome and then ..." opens Chrome at once.
//! Only what does no harm when the rest of the sentence changes its meaning; everything else waits for the end.

use crate::quick::{self, Quick};
use crate::voice::called;

/// One thing somebody is saying, heard again and again while it grows.
#[derive(Default)]
pub struct Talk {
    /// How many words were handed over already, Leap's name included.
    done: usize,
    /// The words that came right after them: the text heard later can have a word more or less.
    next: Vec<String>,
}

/// So many words after an instruction show that it is complete, and that no "but not now" follows.
const AFTER: usize = 3;

/// "Open the mail and find ...": after "and" these begin another instruction.
const VERBS: &[&str] = &[
    "add",
    "ask",
    "bring",
    "build",
    "change",
    "check",
    "click",
    "close",
    "compare",
    "copy",
    "create",
    "delete",
    "do",
    "draw",
    "fill",
    "find",
    "get",
    "give",
    "go",
    "have",
    "i",
    "let",
    "look",
    "make",
    "mark",
    "maximize",
    "minimize",
    "move",
    "open",
    "paste",
    "play",
    "press",
    "pull",
    "put",
    "read",
    "remind",
    "remove",
    "reply",
    "save",
    "scroll",
    "search",
    "select",
    "send",
    "set",
    "show",
    "split",
    "start",
    "summarize",
    "switch",
    "take",
    "tell",
    "type",
    "use",
    "write",
];
/// With one of these, the end of the sentence decides what is meant.
const DEPENDS: &[&str] = &[
    "if", "unless", "when", "whenever", "after", "before", "until", "once", "not", "don't", "never", "instead", "but",
    "no", "wait", "actually", "sorry", "or", "except", "without", "while", "tomorrow", "later",
];

fn plain(word: &str) -> String {
    let w = word.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    w.replace('\u{2019}', "'")
}

/// The words in a text, each with the place it starts.
fn words(text: &str) -> Vec<(usize, &str)> {
    let mut at = 0;
    let mut all = Vec::new();
    for part in text.split(char::is_whitespace) {
        if part.chars().any(char::is_alphanumeric) {
            all.push((at, part));
        }
        at += part.len() + text[at + part.len()..].chars().next().map_or(0, char::len_utf8);
    }
    all
}

/// How many of the words make up the first instruction, when something comes after it.
fn first(words: &[String], raw: &[(usize, &str)]) -> Option<usize> {
    (1..words.len()).find(|&i| {
        let ended = raw[i - 1].1.ends_with(['.', '!', '?', ';']);
        let next = words.get(i + 1).map_or("", String::as_str);
        ended || words[i] == "then" || (words[i] == "and" && (next == "then" || VERBS.contains(&next)))
    })
}

/// Opening, finding and showing things, and nothing that depends on more.
fn harmless(words: &[String]) -> bool {
    let vague = matches!(
        words.last().map(String::as_str),
        Some("it" | "that" | "this" | "them" | "up")
    );
    if vague || words.iter().any(|w| DEPENDS.contains(&w.as_str())) {
        return false;
    }
    let mut w: Vec<&str> = words.iter().map(String::as_str).collect();
    loop {
        let polite = match w[..] {
            ["i", "want" | "need", "you", "to", ..] => 4,
            ["i'd", "like", "you", "to", ..] => 4,
            ["can" | "could" | "would" | "will", "you", ..] => 2,
            [
                "please" | "now" | "okay" | "ok" | "so" | "just" | "and" | "then" | "first" | "also",
                ..,
            ] => 1,
            _ => break,
        };
        w.drain(..polite);
    }
    match w[..] {
        ["open" | "launch" | "find" | "search" | "google" | "show", _, ..] => true,
        ["pull" | "bring" | "look", "up", _, ..] => true,
        ["go" | "switch", "to", _, ..] => true,
        ["put" | "move" | "snap" | "maximize" | "minimize", ..] => quick::parse(&w.join(" ")).is_some(),
        _ => false,
    }
}

impl Talk {
    /// What was said after the part that was handed over.
    pub fn rest<'a>(&self, text: &'a str) -> &'a str {
        if self.done == 0 {
            return text;
        }
        let raw = words(text);
        let fits = |i: &usize| {
            self.next
                .iter()
                .enumerate()
                .all(|(n, w)| raw.get(i + n).is_some_and(|r| plain(r.1) == *w))
        };
        let near = self.done.saturating_sub(4)..=self.done + 4;
        let mut from = near
            .filter(fits)
            .min_by_key(|i| i.abs_diff(self.done))
            .unwrap_or(self.done);
        let all: Vec<String> = raw.iter().map(|w| plain(w.1)).collect();
        while from < all.len() {
            let left: Vec<&str> = all[from..].iter().map(String::as_str).collect();
            from += match left[..] {
                ["and" | "then", ..] => 1,
                // It only repeats what was just handed over.
                ["search" | "look" | "pull" | "bring" | "open", "it", "up", ..] => 3,
                _ => break,
            };
        }
        raw.get(from).map_or("", |w| &text[w.0..])
    }

    /// The next instructions in the text so far that can start now. `started`: the conversation is going on, so no name
    /// is needed. `keys`: a key or button is held to talk, so only what needs no keyboard or mouse can start.
    pub fn early(&mut self, text: &str, started: bool, keys: bool) -> Option<String> {
        let rest = self.rest(text);
        let (named, rest) = if self.done == 0 { called(rest) } else { (false, rest) };
        if self.done == 0 && !started && !named {
            return None;
        }
        let raw = words(rest);
        let all: Vec<String> = raw.iter().map(|w| plain(w.1)).collect();
        let mut end = 0;
        while let Some(n) = first(&all[end..], &raw[end..]) {
            let (this, after) = (&all[end..end + n], &all[end + n..]);
            let wait = after.len() < AFTER || after[..AFTER].iter().any(|w| DEPENDS.contains(&w.as_str()));
            if wait || !harmless(this) {
                break;
            }
            if keys {
                let one = quick::parse(&this.join(" "));
                if !matches!(one, Some(Quick::Open(_) | Quick::Switch(_) | Quick::Window(_))) {
                    break;
                }
                end += n;
                break;
            }
            end += n;
        }
        if end == 0 {
            return None;
        }
        let offset = text.len() - rest.len();
        let stop = offset + raw[end].0;
        self.done = words(&text[..stop]).len();
        self.next = all[end..end + AFTER].to_vec();
        let piece = text[offset..stop].trim();
        Some(piece.trim_end_matches([',', ' ']).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hears the text word by word; returns what started early, with the word it started at, and what was left.
    fn hear(text: &str, started: bool, keys: bool) -> (Vec<(usize, String)>, String) {
        let mut talk = Talk::default();
        let all: Vec<&str> = text.split(' ').collect();
        let early = (1..=all.len())
            .filter_map(|n| Some((n, talk.early(&all[..n].join(" "), started, keys)?)))
            .collect();
        (early, talk.rest(text).to_string())
    }

    #[test]
    fn it_starts_while_the_user_still_talks() {
        let said = "Leap, I want you to open up Anthropic stock right now. Search it up. Then open ChatGPT and split the screen so the stock \
            is on the left. Ask ChatGPT whether I should buy it.";
        let (early, rest) = hear(said, false, false);
        assert_eq!(
            early,
            [
                (14, "I want you to open up Anthropic stock right now.".to_string()),
                (20, "open ChatGPT".to_string())
            ]
        );
        assert!(
            rest.starts_with("split the screen so") && rest.ends_with("buy it."),
            "{rest}"
        );
        let (early, rest) = hear("Open Notepad and write a poem. It should rhyme.", true, true);
        assert_eq!(early, [(5, "Open Notepad".to_string())]);
        assert_eq!(rest, "write a poem. It should rhyme.");
    }

    #[test]
    fn it_waits_when_the_rest_can_change_it() {
        for said in [
            "Open Chrome.",
            "Open Chrome and Notepad side by side please.",
            "Search for salt and pepper mills on the web.",
            "Open the mail, no wait, open the calendar please now.",
            "Open the door, but not now, thanks a lot.",
            "If it rains then open the weather page for me.",
            "Send this to Sam. Then open the calendar for tomorrow.",
            "Delete the file and then open the trash for me.",
            "Move the file to the trash. Then open Chrome for me.",
            "Go to sleep.",
            "Show me that. And then open the calendar for me.",
            "",
        ] {
            assert_eq!(hear(said, true, false).0, [], "{said}");
        }
        // Without the name it is not for Leap, and with a key held a web search needs the keyboard.
        assert_eq!(hear("Open Chrome and then go to the news page.", false, false).0, []);
        assert_eq!(
            hear("Search for cheap flights and then open the first one.", true, true).0,
            []
        );
    }

    /// Leap's own voice says a long request, and its ears follow it as the microphone would give it.
    /// Set `LEAP_VOICE_MODEL` and `PLEXAR_TRANSCRIBE_DLL_DIR` as for `it_hears_words`; get the voices with `samples`.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    #[ignore = "needs both speech engines and their models"]
    fn it_follows_real_speech() {
        use crate::voice::{Engine, RATE, engine_dir};
        let mut mouth = crate::speaker::Speaker::load().unwrap();
        let model = std::env::var_os("LEAP_VOICE_MODEL").expect("set LEAP_VOICE_MODEL");
        let mut ears = Engine::load(&engine_dir(), std::path::Path::new(&model)).unwrap();
        for (voice, said) in [
            (
                "am_michael",
                "Leap, I want you to open up Anthropic stock right now. Search it up. And then I want you to open up ChatGPT, \
                 and split the screen so that Anthropic stock is on the left and ChatGPT is on the right. \
                 Then ask ChatGPT to do deep research on whether I should buy it or not.",
            ),
            (
                "bm_lewis",
                "Leap, open Chrome and then go to the news and tell me what happened today.",
            ),
            (
                "af_heart",
                "Leap, open the calendar, but not the one from work, the other one.",
            ),
        ] {
            let mut all = Vec::new();
            for part in crate::speaker::parts(said) {
                all.extend(mouth.say(voice, &part).unwrap());
            }
            // 24 to 16 kHz.
            let sound: Vec<f32> = (0..all.len() * 2 / 3).map(|i| all[i * 3 / 2]).collect();
            println!("\n{:.1} s: {said}", sound.len() as f32 / RATE as f32);
            let mut talk = Talk::default();
            let (mut at, mut begun) = (RATE * 3 / 2, false);
            while at < sound.len() {
                let t = std::time::Instant::now();
                let text = ears.text(&sound[..at]).unwrap();
                let took = t.elapsed().as_secs_f32();
                if let Some(task) = talk.early(&text, begun, false) {
                    begun = true;
                    println!("  after {:.1} s: {task}", at as f32 / RATE as f32 + took);
                }
                at += ((took + 0.7) * RATE as f32) as usize;
            }
            println!("  at the end: {}", talk.rest(&ears.text(&sound).unwrap()));
        }
    }

    #[test]
    fn the_rest_is_found_when_the_text_changed() {
        let mut talk = Talk::default();
        let early = talk.early("Leap open Chrome and then go to the", false, false);
        assert_eq!(early.as_deref(), Some("open Chrome"));
        assert_eq!(
            talk.rest("Leap, please open up Chrome, and then go to the news."),
            "go to the news."
        );
        assert_eq!(talk.rest("Leap, open Chrome."), "");
        assert_eq!(talk.rest("Leap, open Chrome. Search it up."), "");
    }
}
