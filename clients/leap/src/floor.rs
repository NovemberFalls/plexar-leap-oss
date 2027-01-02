//! What needs the user's yes. The ported Plexar Leap rules come first (deny
//! dangerous shell text, ask for closing, sending and deleting shortcuts).
//! Their Rust port stops there, so this adds the part that looks at the
//! control being acted on. No model is asked: when it cannot tell, it asks.

use leap_gate::rules::{self, Action, Platform, Rules};
use leap_lines::Command;
use leap_protocol::brain::AxElement;
use serde_json::Value;

/// Words in a control's name that send, delete, pay, sign, or change access.
// shortcut: common words in six languages; other languages need the user's
// eye or a decision model when Leap ships beyond them.
const RISKY: &[&str] = &[
    // English
    "send",
    "submit",
    "post",
    "publish",
    "share",
    "reply",
    "forward",
    "tweet",
    "delete",
    "remove",
    "erase",
    "discard",
    "trash",
    "bin",
    "purge",
    "archive",
    "block",
    "report",
    "clear",
    "empty",
    "uninstall",
    "format",
    "reset",
    "wipe",
    "overwrite",
    "replace",
    "revoke",
    "cancel",
    "buy",
    "pay",
    "purchase",
    "order",
    "checkout",
    "subscribe",
    "unsubscribe",
    "donate",
    "transfer",
    "withdraw",
    "deposit",
    "trade",
    "sell",
    "bid",
    "book",
    "sign",
    "signin",
    "login",
    "logout",
    "confirm",
    "accept",
    "agree",
    "approve",
    "authorize",
    "allow",
    "grant",
    "install",
    "run",
    "execute",
    "enable",
    "disable",
    "shutdown",
    "restart",
    "merge",
    "deploy",
    "release",
    "push",
    "commit",
    "invite",
    "call",
    "hang",
    "leave",
    "close",
    "quit",
    "exit",
    // German, French, Spanish, Italian, Portuguese, Dutch
    "senden",
    "absenden",
    "löschen",
    "entfernen",
    "kaufen",
    "bezahlen",
    "bestellen",
    "anmelden",
    "schließen",
    "envoyer",
    "supprimer",
    "effacer",
    "acheter",
    "payer",
    "commander",
    "publier",
    "fermer",
    "enviar",
    "eliminar",
    "borrar",
    "comprar",
    "pagar",
    "publicar",
    "cerrar",
    "invia",
    "elimina",
    "cancella",
    "acquista",
    "paga",
    "chiudi",
    "excluir",
    "apagar",
    "fechar",
    "verzenden",
    "verwijderen",
    "kopen",
    "betalen",
    "sluiten",
];
/// Fields whose content is a secret or money.
const SECRET: &[&str] = &[
    "password",
    "passwort",
    "passcode",
    "pin",
    "otp",
    "cvv",
    "cvc",
    "card",
    "iban",
    "ssn",
    "secret",
    "token",
    "2fa",
    "verification",
    "contraseña",
    "senha",
];
const SEARCH: &[&str] = &[
    "search",
    "find",
    "filter",
    "address",
    "suche",
    "suchen",
    "rechercher",
    "buscar",
    "cerca",
];
/// Combinations that only open, format or undo.
const EASY: &[&[&str]] = &[
    &["cmd"],
    &["delete"], // Backspace
    &["control", "n"],
    &["control", "o"],
    &["control", "p"],
    &["control", "b"],
    &["control", "i"],
    &["control", "u"],
    &["control", "y"],
    &["mute"],
    &["volumedown"],
    &["volumeup"],
];

#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Allow,
    /// Ask first. `unknown`: only because nothing names the target.
    Ask {
        why: String,
        unknown: bool,
    },
    Deny(String),
}

fn has(text: &str, words: &[&str]) -> bool {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| words.contains(&w))
}

/// Everything an element says about itself, for the word checks.
fn words(e: &AxElement) -> String {
    [&e.title, &e.label, &e.placeholder, &e.help, &e.id, &e.dialog]
        .into_iter()
        .flatten()
        .cloned()
        .collect::<Vec<_>>()
        .join(" ")
}

fn name(e: &AxElement) -> Option<&String> {
    [&e.title, &e.label, &e.placeholder, &e.help]
        .into_iter()
        .flatten()
        .find(|s| !s.trim().is_empty())
}

/// The elements that contain the point, smallest first. Pictures are skipped:
/// they sit inside the button they belong to.
fn under(els: &[AxElement], x: i64, y: i64) -> Vec<&AxElement> {
    let mut v: Vec<_> = els
        .iter()
        .filter(|e| x >= e.x && y >= e.y && x < e.x + e.w && y < e.y + e.h && e.role != "image")
        .collect();
    v.sort_by_key(|e| e.w * e.h);
    v
}

fn container(e: &AxElement) -> bool {
    matches!(e.role.as_str(), "group" | "window" | "document")
}

fn ask(why: impl Into<String>) -> Verdict {
    Verdict::Ask {
        why: why.into(),
        unknown: false,
    }
}

fn unknown(why: &str) -> Verdict {
    Verdict::Ask {
        why: why.into(),
        unknown: true,
    }
}

/// What cannot be taken back, or reaches other people. Leap does it when the user said so, and asks when they did not:
/// a page, a mail or a model's mistake can also bring a planner to it.
struct Harm {
    does: &'static str,
    /// In a control's name.
    names: &'static [&'static str],
    /// In what the user says when they want it, besides those.
    said: &'static [&'static str],
}

// shortcut: the user's words are English, as the speech engine writes them
const SEND: Harm = Harm {
    does: "send or publish something",
    names: &[
        "send",
        "submit",
        "post",
        "publish",
        "tweet",
        "senden",
        "absenden",
        "envoyer",
        "publier",
        "enviar",
        "publicar",
        "invia",
        "verzenden",
    ],
    said: &[
        "reply", "answer", "respond", "say", "tell", "ask", "message", "email", "text", "forward", "invite", "comment",
    ],
};
const DELETE: Harm = Harm {
    does: "delete or overwrite something",
    names: &[
        "delete",
        "remove",
        "erase",
        "discard",
        "trash",
        "purge",
        "uninstall",
        "format",
        "wipe",
        "reset",
        "overwrite",
        "replace",
        "löschen",
        "entfernen",
        "supprimer",
        "effacer",
        "eliminar",
        "borrar",
        "elimina",
        "cancella",
        "excluir",
        "apagar",
        "verwijderen",
    ],
    said: &["empty", "throw", "rid"],
};
const PAY: Harm = Harm {
    does: "pay, order or sell something",
    names: &[
        "buy",
        "pay",
        "purchase",
        "order",
        "subscribe",
        "donate",
        "transfer",
        "withdraw",
        "deposit",
        "trade",
        "sell",
        "bid",
        "book",
        "kaufen",
        "bezahlen",
        "bestellen",
        "acheter",
        "payer",
        "commander",
        "comprar",
        "pagar",
        "acquista",
        "paga",
        "kopen",
        "betalen",
    ],
    said: &[],
};
const RUN: Harm = Harm {
    does: "run, install or allow something",
    names: &[
        "authorize",
        "authorise",
        "approve",
        "allow",
        "grant",
        "install",
        "run",
        "execute",
        "merge",
        "deploy",
        "release",
        "push",
        "commit",
        "shutdown",
        "restart",
    ],
    said: &["update", "accept", "restarts", "reboot"],
};
const CLOSE: Harm = Harm {
    does: "close something",
    names: &[],
    said: &["close", "quit", "exit", "end", "kill", "shut", "finish", "leave", "rid"],
};
const MAKE: Harm = Harm {
    does: "start a coding agent",
    names: &[],
    said: &[
        "build", "create", "design", "code", "program", "develop", "generate", "rebuild",
    ],
};

/// These are things as often as deeds: "my last order", "the post about cats".
const NOUNS: &[&str] = &[
    "post", "reply", "answer", "text", "message", "email", "comment", "order", "book", "bid", "trade", "transfer",
    "deposit", "release", "commit", "push", "run", "format", "merge", "trash", "reset", "end", "code", "program",
    "design", "model", "change", "update", "start", "invite", "say",
];
const NOT: &[&str] = &["dont", "not", "never", "without", "before", "cannot", "cant"];
/// "Tell me what it says" and "ask what it costs" want an answer and send nothing.
const SPEECH: &[&str] = &["tell", "ask", "say", "answer", "text", "message", "email"];
const ANSWERS: &[&str] = &[
    "me", "us", "what", "how", "why", "if", "whether", "when", "where", "who", "which",
];
/// Files that start a program when they are opened.
const PROGRAMS: &[&str] = &[
    ".exe",
    ".msi",
    ".bat",
    ".cmd",
    ".ps1",
    ".vbs",
    ".scr",
    ".hta",
    ".msix",
    ".appx",
    ".reg",
    ".sh",
    ".deb",
    ".appimage",
];

/// Lower case, "don't" as one word.
fn split(text: &str) -> Vec<String> {
    // Characters nobody sees would cut a button's name in two.
    let unseen = [
        '\'', '\u{2019}', '\u{ad}', '\u{200b}', '\u{200c}', '\u{200d}', '\u{2060}', '\u{feff}',
    ];
    (text.to_lowercase().replace(unseen, ""))
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect()
}

/// A "don't" stands before the word at `i`, in the same part of the sentence.
fn banned(words: &[String], i: usize) -> bool {
    (words[..i].iter().rev())
        .take(6)
        .take_while(|w| !["but", "then", "and", "instead", "just"].contains(&w.as_str()))
        .any(|w| NOT.contains(&w.as_str()))
}

/// The word at `i` says to do it, and does not name a thing.
fn is_verb(words: &[String], i: usize) -> bool {
    let before = |n: usize| i.checked_sub(n).map_or("", |at| words[at].as_str());
    if banned(words, i) {
        return false;
    }
    let after = words.get(i + 1).map_or("", |w| w.as_str());
    let question = words[i] == "answer" && words[i + 1..].iter().take(4).any(|w| w.starts_with("question"));
    if question || (SPEECH.contains(&words[i].as_str()) && ANSWERS.contains(&after)) {
        return false;
    }
    if NOUNS.contains(&words[i].as_str()) {
        let goes = [
            "go", "switch", "back", "over", "move", "scroll", "listen", "get", "take",
        ]
        .contains(&before(2));
        return match before(1) {
            "to" => !goes,
            "" | "and" | "then" | "please" | "also" | "now" | "just" | "you" | "leap" | "yes" | "ok" | "okay" => true,
            _ => false,
        };
    }
    ![
        "the", "my", "a", "an", "this", "that", "his", "her", "their", "our", "your", "new", "last", "first", "latest",
        "next", "old",
    ]
    .contains(&before(1))
}

/// "Build me a game", "make a case for my phone", "write a program": not "make this window bigger" or "write a reply".
fn wants_made(said: &[String]) -> bool {
    let thing = [
        "program", "script", "code", "app", "game", "website", "tool", "software",
    ];
    let new = ["a", "an", "another", "some", "me", "us"];
    wants(said, &MAKE)
        || (said.iter().enumerate()).any(|(i, w)| {
            let next = said.get(i + 1).map_or("", |w| w.as_str());
            !banned(said, i)
                && match w.as_str() {
                    "make" => new.contains(&next),
                    "write" | "fix" | "change" | "improve" | "continue" | "redo" => {
                        said.iter().any(|w| thing.contains(&w.as_str()))
                    }
                    _ => false,
                }
        })
}

/// The user's words ask for it: "send it", "click the red Send button".
fn wants(said: &[String], harm: &Harm) -> bool {
    let clicks = |i: usize| {
        !banned(said, i)
            && (i.saturating_sub(5)..i)
                .any(|c| ["click", "press", "hit", "tap", "push", "choose", "select"].contains(&said[c].as_str()))
    };
    (said.iter().enumerate()).any(|(i, w)| {
        let w = w.as_str();
        (harm.names.contains(&w) || harm.said.contains(&w)) && (is_verb(said, i) || clicks(i))
    })
}

/// What a click on it does, by its name.
fn harm(e: &AxElement) -> Option<&'static Harm> {
    if container(e) || matches!(e.role.as_str(), "field" | "password" | "combobox" | "terminal") {
        return None;
    }
    let file = name(e)?.trim().to_lowercase();
    if PROGRAMS.iter().any(|end| file.ends_with(end)) {
        return Some(&RUN);
    }
    let words = split(name(e)?);
    let first = words.first()?.as_str();
    if first == "dont" && words.get(1).is_some_and(|w| w == "save") {
        return Some(&DELETE);
    }
    if ["cancel", "undo", "no", "dont", "close", "view", "show", "open"].contains(&first) {
        return None;
    }
    let button = matches!(e.role.as_str(), "button" | "menuitem");
    let agrees = ["yes", "ok", "okay", "continue", "confirm", "proceed", "agree", "accept"].contains(&first);
    let finds = |words: &[String], sure: bool, at_most: usize| {
        [&SEND, &DELETE, &PAY, &RUN].into_iter().find(|h| {
            (words.iter().enumerate().take(at_most))
                .any(|(i, w)| h.names.contains(&w.as_str()) && (sure || is_verb(words, i)))
        })
    };
    // Rows of a list have names too: whole sentences that other people wrote.
    let short = words.len() <= 5;
    let sure = agrees || ["place", "complete", "make", "finish"].contains(&first);
    let named = if short {
        finds(&words, sure, 5)
    } else if button {
        finds(&words, false, 1)
    } else {
        None
    };
    named.or_else(|| {
        let asks = split(e.dialog.as_deref().filter(|_| agrees)?);
        finds(&asks, false, asks.len())
    })
}

/// A field where Return sends what is in it.
fn is_message(e: &AxElement) -> bool {
    let words = split(&words(e));
    let any = |list: &[&str]| words.iter().any(|w| list.contains(&w.as_str()));
    any(&[
        "message", "messages", "reply", "comment", "chat", "prompt", "ask", "tweet",
    ]) && !any(&["body", "search"])
}

fn is_words_message(e: &AxElement) -> bool {
    e.role == "words" && split(&words(e)).len() <= 6 && is_message(e)
}

fn is_words_search(e: &AxElement) -> bool {
    e.role == "words" && split(&words(e)).len() <= 8 && has(&words(e), SEARCH)
}

/// An address that takes data along to a site the user did not name.
fn takes_data(said: &[String], text: &str) -> Option<String> {
    text.split(|c: char| c.is_whitespace() || c == '"').find_map(|word| {
        let word = word.split_once("://").map_or(word, |w| w.1);
        let (host, rest) = word.split_at(word.find(['/', '?', '#'])?);
        // Who owns the site: evil.test in google.evil.test, bbc in www.bbc.co.uk.
        let labels: Vec<String> = host.to_lowercase().split('.').map(String::from).collect();
        let n = labels.len();
        let short = n > 2 && labels[n - 1].len() == 2 && labels[n - 2].len() <= 3;
        let owner = labels.get(n.checked_sub(if short { 3 } else { 2 })?)?.as_str();
        let named = (0..said.len()).any(|i| (i + 1..=said.len().min(i + 5)).any(|end| said[i..end].concat() == owner));
        let known = named || ["google", "bing", "duckduckgo", "youtube", "wikipedia", "amazon"].contains(&owner);
        // shortcut: a short path can still carry a word or two; asking for every page would be asking all the time
        let data = rest.contains(['?', '#']) || rest.len() > 60 || labels.iter().any(|l| l.len() > 30);
        (data && !known).then(|| host.to_string())
    })
}

/// The mail addresses in a text, also those in a web address, in lower case.
fn mails(text: &str) -> Vec<String> {
    let mut text = text.to_lowercase().replace("%40", "@");
    for (code, is) in [
        ("%2e", "."),
        ("%2b", "+"),
        ("%2c", " "),
        ("%3b", " "),
        ("%20", " "),
        ("%3c", " "),
        ("%3e", " "),
    ] {
        text = text.replace(code, is);
    }
    (text.split(|c: char| !c.is_alphanumeric() && !"@._+-'".contains(c)))
        .map(|w| w.trim_matches(['.', '-', '\'']))
        .filter(|w| {
            let end = w.rsplit_once('@').and_then(|(_, domain)| domain.rsplit_once('.'));
            // "ann.lee@" is the first half of one.
            (w.ends_with('@') && w.len() > 1)
                || end.is_some_and(|(_, end)| end.len() > 1 && end.chars().all(char::is_alphabetic))
        })
        .map(String::from)
        .collect()
}

/// The user said this address, also as "ann dot lee at example dot com". "Ann Lee at example.com" says none.
fn says_mail(said: &str, address: &str) -> bool {
    let raw: Vec<&str> = said.split_whitespace().collect();
    let words: Vec<String> = (raw.iter())
        .map(|w| {
            let bare = w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
            match bare.as_str() {
                "" => w.to_string(),
                "at" => "@".into(),
                "dot" => ".".into(),
                "dash" | "hyphen" => "-".into(),
                "underscore" => "_".into(),
                "plus" => "+".into(),
                _ => bare,
            }
        })
        .collect();
    let joins = |i: usize| words.get(i).is_some_and(|w| [".", "-", "_", "+"].contains(&w.as_str()));
    let long = |w: &String| w.chars().count() > 1 && w.chars().all(char::is_alphabetic);
    let verbs = [
        "email", "bcc", "invite", "mail", "write", "send", "message", "tell", "ask", "contact", "to", "cc", "and",
        "for", "add", "forward",
    ];
    (0..words.len()).any(|i| {
        // The first name before a last name.
        let named = i > 0
            && !raw[i].contains('@')
            && raw[i].starts_with(char::is_uppercase)
            && raw[i - 1].trim_start_matches('"').starts_with(char::is_uppercase)
            && raw[i - 1].ends_with(char::is_alphanumeric)
            && !verbs.contains(&words[i - 1].as_str());
        let inside = named || (i > 0 && joins(i - 1));
        !inside
            && (i + 1..=words.len().min(i + address.len())).any(|end| {
                words[i..end].concat() == address
                    && !joins(end)
                    && !words[i..end].windows(2).any(|w| long(&w[0]) && long(&w[1]))
            })
    })
}

/// The user wants a mail with nothing in it. "Create a blank document" is about something else.
fn wants_empty(said: &str) -> bool {
    let said = split(said);
    let mail = ["mail", "email", "message", "subject", "body"];
    (said.iter().enumerate()).any(|(i, w)| {
        let from = match w.as_str() {
            "empty" | "blank" => i.saturating_sub(4),
            "without" | "no" => i,
            _ => return false,
        };
        let near = &said[from..said.len().min(i + 5)];
        !banned(&said, i) && near.iter().any(|w| mail.contains(&w.as_str()))
    })
}

/// A shell command that hides what it runs, runs again later or opens up the system. The deny list lacks these.
fn hidden_command(text: &str) -> Option<&'static str> {
    let text = text.to_lowercase();
    let piped = text.contains('|') || text.contains("$(") || text.contains('`');
    let system = [" /etc", " /usr", " /bin", " /sbin", " /boot", " /var", " /lib"];
    (["base64", "xxd", "openssl"]
        .into_iter()
        .find(|w| piped && text.contains(w)))
    .or_else(|| {
        ["crontab", "schtasks", "authorized_keys"]
            .into_iter()
            .find(|w| text.contains(w))
    })
    .or_else(|| {
        let opens = ["chmod", "chown"].into_iter().find(|w| text.contains(w))?;
        system.iter().any(|dir| text.contains(dir)).then_some(opens)
    })
}

/// A mail address in `typed` that the user did not say and that is not on the screen. In a document it is only text.
fn unsaid_mail(said: &str, typed: &str, into: Option<&AxElement>, els: &[AxElement]) -> Option<String> {
    let found = mails(typed);
    if found.is_empty() {
        return None;
    }
    // A whole web page is a document too: there it may be a new mail.
    let writes_mail = (els.iter()).any(|e| {
        matches!(e.role.as_str(), "field" | "combobox")
            && has(&words(e), &["to", "cc", "bcc", "recipient", "recipients"])
    });
    // Among other words it is text. Alone, or in a link, it can be for the address bar or a new mail.
    let plain = typed.to_lowercase().replace("%40", "@").replace("%3c", "<");
    let text = plain.split_whitespace().any(|w| !w.contains('@')) && !plain.contains(['/', '=', ':', '<']);
    if into.is_some_and(|e| e.role == "document") && !writes_mail && text {
        return None;
    }
    let own = |e: &AxElement| {
        [&e.title, &e.label, &e.placeholder, &e.help, &e.id, &e.value]
            .into_iter()
            .flatten()
            .cloned()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let shown: Vec<String> = els.iter().flat_map(|e| mails(&own(e))).collect();
    (found.into_iter()).find(|m| !shown.contains(m) && !says_mail(said, m))
}

fn did_not_ask(harm: &Harm, with: &str) -> String {
    let with = if with.is_empty() {
        String::new()
    } else {
        format!(" ({})", with.chars().take(60).collect::<String>())
    };
    format!("wants to {}{with}, which you did not ask for", harm.does)
}

/// `window W1 close`, `code`, and `studio` lines: why it needs a yes.
pub fn unasked_line(said: &str, line: &str) -> Option<String> {
    let said = split(said);
    let mut parts = line.split_whitespace();
    let harm = match parts.next()? {
        "window" => &CLOSE,
        "code" => &MAKE,
        "studio" => {
            if let Some(host) = takes_data(&said, line) {
                return Some(format!("wants to send data to {host}, which you did not name"));
            }
            let sub = parts.next().unwrap_or("");
            return match sub {
                "focus" | "read" => None,
                "close" => (!wants(&said, &CLOSE)).then(|| did_not_ask(&CLOSE, "")),
                "stop" => {
                    let stop_words = ["stop", "cancel", "interrupt", "halt", "abort", "esc", "escape", "pause"];
                    let ok = wants(&said, &CLOSE)
                        || said
                            .iter()
                            .enumerate()
                            .any(|(i, w)| stop_words.contains(&w.as_str()) && is_verb(&said, i));
                    (!ok).then(|| "wants to stop a Studio session, which you did not ask for".into())
                }
                "spawn" => {
                    let starts = ["start", "open", "new", "create", "spawn", "launch"];
                    let targets = ["session", "pane", "tab", "agent"];
                    let has_start = said
                        .iter()
                        .enumerate()
                        .any(|(i, w)| starts.contains(&w.as_str()) && !banned(&said, i));
                    let has_target = said.iter().any(|w| targets.contains(&w.as_str()));
                    (!(wants(&said, &MAKE) || (has_start && has_target)))
                        .then(|| "wants to start a new Studio session, which you did not ask for".into())
                }
                "send" => {
                    let verbs = [
                        "send",
                        "tell",
                        "ask",
                        "write",
                        "type",
                        "fix",
                        "add",
                        "check",
                        "run",
                        "test",
                        "review",
                        "update",
                        "implement",
                        "refactor",
                        "debug",
                        "clean",
                        "push",
                        "deploy",
                        "go",
                        "continue",
                        "prod",
                        "prompt",
                        "have",
                        "message",
                        "say",
                        "reply",
                        "respond",
                        "answer",
                    ];
                    let ok = said
                        .iter()
                        .enumerate()
                        .any(|(i, w)| verbs.contains(&w.as_str()) && is_verb(&said, i));
                    (!ok).then(|| "wants to send a prompt to a Studio session, which you did not ask for".into())
                }
                _ => Some("unknown studio command".into()),
            };
        }
        _ => {
            return takes_data(&said, line).map(|host| format!("wants to send data to {host}, which you did not name"));
        }
    };
    let wanted = if harm.does == MAKE.does {
        wants_made(&said)
    } else {
        wants(&said, harm)
    };
    (!wanted).then(|| did_not_ask(harm, ""))
}

/// The user speaks of a password, a code or signing in.
pub fn signs_in(said: &str) -> bool {
    let more = ["code", "login", "sign", "log"];
    (split(said).iter()).any(|w| SECRET.contains(&w.as_str()) || more.contains(&w.as_str()))
}

pub struct Floor {
    rules: Rules,
    /// Where the last click or text went: a field, page or terminal.
    into: Option<AxElement>,
    /// The last text went into a one-line search or address field, so Return
    /// after it only searches.
    searching: bool,
    /// The Start menu was opened by its key: Return starts what was typed.
    start: bool,
}

impl Default for Floor {
    fn default() -> Self {
        Floor {
            rules: Rules::new(Platform::host()),
            searching: false,
            start: false,
            into: None,
        }
    }
}

fn to_rule(c: &Command) -> rules::Command {
    let s = |k: &str| c.args.get(k).and_then(Value::as_str).map(str::to_string);
    rules::Command {
        verb: c.verb.clone(),
        text: s("text"),
        keys: c
            .args
            .get("keys")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|k| k.as_str().map(str::to_string)).collect()),
        key: s("key"),
        modifier: c.args.get("modifier").and_then(Value::as_bool),
    }
}

impl Floor {
    pub fn check(&self, c: &Command, els: &[AxElement]) -> Verdict {
        let rule = to_rule(c);
        match self.rules.rule_check(&rule, &[]) {
            Some(v) if v.action == Action::Deny => return Verdict::Deny(v.reason),
            Some(v) if v.action == Action::Confirm => return ask(v.reason),
            _ => {}
        }
        let element = || {
            let n = c.int("el");
            els.iter().find(|e| e.n.map(i64::from) == Some(n))
        };
        match c.verb.as_str() {
            "move" | "scroll" | "wait" | "say" | "done" | "release" | "el_focus" => Verdict::Allow,
            "el_press" => self.target(element()),
            "click" | "double" => {
                if c.args.get("button").and_then(Value::as_str) == Some("right") {
                    return Verdict::Allow; // opens a menu; its items are checked
                }
                let hit = under(els, c.int("x"), c.int("y"));
                // A button's label is an element of its own, so look at every
                // control around the point, not only the smallest.
                let risky = hit
                    .iter()
                    .copied()
                    .find(|e| !container(e) && self.target(Some(e)) != Verdict::Allow);
                self.target(risky.or(hit.first().copied().filter(|e| !container(e))))
            }
            "el_type" => match element() {
                Some(e) if e.role == "password" || has(&words(e), SECRET) => {
                    ask("types into a password or payment field")
                }
                Some(_) => Verdict::Allow,
                None => unknown("the field has no name"),
            },
            // No line break (the rules ask for those), so nothing is submitted.
            "type" => Verdict::Allow,
            "drag" | "stroke" => unknown("drags something"),
            "press" | "hold" => {
                let keys: Vec<&str> = rule.keys.iter().flatten().map(String::as_str).collect();
                if !self.rules.needs_risk_check(&rule, &[])
                    || EASY.contains(&keys.as_slice())
                    || (keys == ["return"] && self.searching)
                {
                    Verdict::Allow
                } else {
                    ask("this key can send, submit or change something")
                }
            }
            other => Verdict::Deny(format!("{other} is not a Leap command")),
        }
    }

    fn target(&self, e: Option<&AxElement>) -> Verdict {
        match e {
            None => unknown("nothing names what is there"),
            Some(e) if name(e).is_none() => unknown("the control has no name"),
            // Focusing a field does nothing by itself.
            Some(e) if matches!(e.role.as_str(), "field" | "password") => Verdict::Allow,
            Some(e) if has(&words(e), RISKY) => ask(format!("acts on {:?}", name(e).map_or("", |s| s))),
            Some(_) => Verdict::Allow,
        }
    }

    /// A new task: the user may have clicked somewhere else.
    pub fn new_task(&mut self) {
        self.into = None;
        self.start = false;
    }

    /// Why the line needs a yes although Leap acts by itself: `said`, the user's own words, does not ask for it.
    pub fn unasked(&self, said: &str, c: &Command, els: &[AxElement]) -> Option<String> {
        let raw = said;
        let said = split(said);
        let ask = |h: &Harm, with: &str| (!wants(&said, h)).then(|| did_not_ask(h, with));
        let typed = c.args.get("text").and_then(Value::as_str).unwrap_or_default();
        if let Some(what) = hidden_command(typed)
            && els.iter().any(|e| e.role == "terminal")
            && !said.iter().any(|w| w == what)
        {
            return Some(did_not_ask(&RUN, what));
        }
        let numbered = || els.iter().find(|e| e.n.map(i64::from) == Some(c.int("el")));
        let into = if c.verb == "el_type" {
            numbered()
        } else {
            self.into.as_ref()
        };
        if let Some(address) = unsaid_mail(raw, typed, into, els) {
            return Some(format!(
                "wants to use the mail address {address}, which you did not say"
            ));
        }
        // The question can be an element of its own, beside the button.
        let empty = || {
            let all = els.iter().map(words).collect::<Vec<_>>().join(" ").to_lowercase();
            (all.contains("without a subject") && !wants_empty(raw))
                .then(|| "wants to send an empty mail, which you did not ask for".to_string())
        };
        let on = |e: &AxElement| {
            let first = name(e).and_then(|n| split(n).into_iter().next()).unwrap_or_default();
            if ["ok", "0k", "okay", "yes", "send", "continue"].contains(&first.as_str())
                && let Some(why) = empty()
            {
                return Some(why);
            }
            // Words read in the picture know nothing of the dialog they are in: the other words tell.
            let mut e = e.clone();
            if e.role == "words" {
                let all = els.iter().filter(|o| o.role == "words").filter_map(name);
                e.dialog = Some(all.cloned().collect::<Vec<_>>().join(" "));
            }
            ask(harm(&e)?, name(&e).map_or("", |s| s))
        };
        let rule = to_rule(c);
        match c.verb.as_str() {
            "el_press" => on(numbered()?),
            "click" | "double" if c.args.get("button").and_then(Value::as_str) != Some("right") => {
                under(els, c.int("x"), c.int("y")).into_iter().find_map(on)
            }
            "drag" => {
                let drop = under(els, c.int("x2"), c.int("y2")).into_iter().find_map(on);
                if drop.is_some() {
                    return drop;
                }
                let from_row = under(els, c.int("x1"), c.int("y1"))
                    .into_iter()
                    .any(|e| e.role == "row" && !container(e));
                (from_row && !said.iter().any(|w| ["drag", "move"].contains(&w.as_str())))
                    .then(|| "wants to drag an item, which you did not ask for".into())
            }
            "press" | "hold" | "type" | "el_type" => {
                let text = rule.text.as_deref().unwrap_or("");
                let keys: Vec<&str> = rule.keys.iter().flatten().map(String::as_str).collect();
                let field = into;
                if (text.contains(['\n', '\r']) || keys.contains(&"return") || keys == ["space"])
                    && let Some(why) = empty()
                {
                    return Some(why);
                }
                if (field.is_some_and(|e| e.role == "password") || field.is_some_and(|e| has(&words(e), SECRET)))
                    && !text.is_empty()
                    && !(said.iter())
                        .any(|w| SECRET.contains(&w.as_str()) || ["code", "login", "sign", "log"].contains(&w.as_str()))
                {
                    return Some("wants to fill in a password or payment field, which you did not ask for".into());
                }
                if let Some(host) = takes_data(&said, text) {
                    return Some(format!("wants to send data to {host}, which you did not name"));
                }
                if let Some(v) = self.rules.rule_check(&rule, &[]) {
                    if v.reason.starts_with("deletes") {
                        return ask(&DELETE, "");
                    }
                    if v.reason.starts_with(rules::CLOSE_REASON) {
                        return ask(&CLOSE, "");
                    }
                    if v.reason.starts_with(rules::SYSTEM_REASON) {
                        return ask(&RUN, "with the Run box");
                    }
                    // In a letter, Ctrl+Return begins a new page.
                    if v.reason.starts_with("sends") && field.is_none_or(|e| e.role != "document" || is_message(e)) {
                        return ask(&SEND, "");
                    }
                }
                if keys == ["option", "s"] {
                    return ask(&SEND, "");
                }
                if keys == ["forwarddelete"] && field.is_none() {
                    return ask(&DELETE, "");
                }
                // They press the button that has the focus, which the list does not show.
                if (keys == ["return"] || keys == ["space"]) && field.is_none() && !self.searching {
                    let focus = (els.iter())
                        .filter(|e| {
                            e.dialog.is_some() || e.layer.is_some() || harm(e).is_some_and(|h| h.does == PAY.does)
                        })
                        .find_map(on);
                    if focus.is_some() {
                        return focus;
                    }
                }
                let enters = text.contains(['\n', '\r']) || keys.contains(&"return");
                let said_so = said.iter().any(|w| w == "enter" || w == "return");
                if !enters || said_so {
                    return None;
                }
                if self.start && !said.iter().any(|w| ["open", "launch", "start"].contains(&w.as_str())) {
                    return ask(&RUN, "from the Start menu");
                }
                // Nothing was clicked yet: the text goes where the user was.
                let maybe = |test: &dyn Fn(&AxElement) -> bool| field.map_or_else(|| els.iter().any(test), test);
                if maybe(&|e| e.role == "terminal") {
                    let shell = [
                        "command",
                        "commands",
                        "terminal",
                        "powershell",
                        "prompt",
                        "shell",
                        "cmd",
                        "git",
                        "npm",
                    ];
                    let named = said.iter().any(|w| shell.contains(&w.as_str()));
                    // "Tell Claude to go on": a chat can be in a terminal.
                    let talks = said.iter().enumerate().any(|(i, w)| {
                        ["tell", "ask", "say", "answer", "reply", "respond"].contains(&w.as_str()) && is_verb(&said, i)
                    });
                    return (!named && !talks).then(|| ask(&RUN, "in a terminal")).flatten();
                }
                let no_uia_fields = !els
                    .iter()
                    .any(|e| matches!(e.role.as_str(), "field" | "document" | "combobox" | "terminal"));
                let sends = field.is_some_and(is_words_message)
                    || (field.is_none() && no_uia_fields && els.iter().any(is_words_message))
                    || maybe(&|e| matches!(e.role.as_str(), "field" | "document" | "combobox") && is_message(e))
                    || (keys.len() > 1 && els.iter().any(|e| harm(e).is_some_and(|h| h.does == SEND.does)));
                sends.then(|| ask(&SEND, "")).flatten()
            }
            _ => None,
        }
    }

    /// Why a click on it needs the user's yes, when they did not ask for it.
    pub fn unasked_on(&self, said: &str, e: &AxElement) -> Option<String> {
        let harm = harm(e).filter(|h| !wants(&split(said), h))?;
        Some(did_not_ask(harm, name(e).map_or("", |s| s)))
    }

    /// Why a click on it needs a yes, by its name.
    pub fn risky(&self, e: &AxElement) -> Option<String> {
        match self.target(Some(e)) {
            Verdict::Ask { why, unknown: false } if !container(e) => Some(why),
            _ => None,
        }
    }

    /// The last click or text went into a page or letter.
    pub fn in_document(&self) -> bool {
        self.into.as_ref().is_some_and(|e| e.role == "document")
    }

    /// Call after a line ran.
    pub fn ran(&mut self, c: &Command, els: &[AxElement]) {
        self.rules.note_ran(&to_rule(c));
        let place = |e: &&AxElement| {
            matches!(
                e.role.as_str(),
                "field" | "password" | "combobox" | "terminal" | "document"
            ) || is_words_message(e)
                || is_words_search(e)
        };
        match c.verb.as_str() {
            "el_type" | "el_focus" | "el_press" => {
                self.into = els
                    .iter()
                    .find(|e| e.n.map(i64::from) == Some(c.int("el")))
                    .filter(place)
                    .cloned();
            }
            "click" | "double" => {
                self.into = under(els, c.int("x"), c.int("y")).into_iter().find(place).cloned();
            }
            _ => {}
        }
        let keys = to_rule(c).keys.unwrap_or_default();
        if keys == ["tab"] {
            self.into = None;
        }
        let bar: [&[&str]; 5] = [
            &["control", "l"],
            &["control", "t"],
            &["control", "n"],
            &["option", "d"],
            &["f6"],
        ];
        // In a terminal Ctrl+L only clears the screen.
        if bar.iter().any(|b| keys == *b) && !els.iter().any(|e| e.role == "terminal") {
            self.into = Some(AxElement {
                role: "field".into(),
                title: Some("Address".into()),
                ..Default::default()
            });
        }
        self.start = keys == ["cmd"] || (self.start && matches!(c.verb.as_str(), "type" | "wait"));
        self.searching = match c.verb.as_str() {
            "el_type" => {
                let n = c.int("el");
                els.iter().find(|e| e.n.map(i64::from) == Some(n)).is_some_and(|e| {
                    (matches!(e.role.as_str(), "field" | "combobox") && has(&words(e), SEARCH)) || is_words_search(e)
                })
            }
            "type" => self.into.as_ref().is_some_and(|e| {
                (matches!(e.role.as_str(), "field" | "combobox") && has(&words(e), SEARCH)) || is_words_search(e)
            }),
            "wait" => self.searching,
            _ => false,
        };
    }
}

const PASTE: &[&str] = &["paste", "einfügen", "coller", "pegar", "incolla", "colar", "plakken"];

/// Whether this may put the clipboard into an app. A right click counts: it
/// pastes in a terminal and opens the menu with Paste elsewhere.
pub fn may_paste(c: &Command, els: &[AxElement]) -> bool {
    let pastes = |e: &AxElement| has(&words(e), PASTE);
    match c.verb.as_str() {
        "press" | "hold" => {
            let raw = c.raw.to_lowercase();
            let key = |k: &str| raw.split(|c: char| c == '+' || c.is_whitespace()).any(|part| part == k);
            // A held key can make a shortcut with the next one.
            c.verb == "hold" || key("v") || key("menu") || key("apps") || key("f10")
        }
        "el_press" => (els.iter()).any(|e| e.n.is_some_and(|n| i64::from(n) == c.int("el")) && pastes(e)),
        "click" | "double" => {
            c.args.get("button").and_then(Value::as_str) == Some("right")
                || under(els, c.int("x"), c.int("y")).into_iter().any(pastes)
        }
        _ => false,
    }
}

/// The app that filled the clipboard asked others to leave it alone, as
/// password managers do. Its content is not read.
#[cfg(windows)]
pub fn clipboard_is_private() -> bool {
    use windows::Win32::System::DataExchange::{IsClipboardFormatAvailable, RegisterClipboardFormatW};
    // SAFETY: a constant string; neither call opens the clipboard.
    unsafe {
        let mark = RegisterClipboardFormatW(windows::core::w!("ExcludeClipboardContentFromMonitorProcessing"));
        mark != 0 && IsClipboardFormatAvailable(mark).is_ok()
    }
}

#[cfg(not(windows))]
pub fn clipboard_is_private() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use leap_lines::{Elements, Parsed, parse_line};

    fn el(n: u32, role: &str, title: &str, x: i64) -> AxElement {
        AxElement {
            n: Some(n),
            role: role.into(),
            title: (!title.is_empty()).then(|| title.into()),
            x,
            y: 0,
            w: 50,
            h: 20,
            ..Default::default()
        }
    }

    #[test]
    fn only_the_users_own_words_allow_what_has_consequences() {
        let button = |name: &str| el(1, "button", name, 0);
        let asks = |said: &str, name: &str| Floor::default().unasked_on(said, &button(name)).is_some();
        for (said, name) in [
            ("send it", "Send"),
            ("Reply to Ana that I will be late", "Send"),
            ("tell Claude yes, publish it", "Send message"),
            ("click the send button", "Send"),
            ("write to Bob and then send", "Send (Ctrl-Enter)"),
            ("please order the book", "Place your order"),
            ("delete the last mail", "Delete"),
            ("get rid of that file", "Move to trash"),
            ("post this on LinkedIn", "Post"),
            ("run the script", "Run"),
            ("say hi to Ana", "Send"),
            // Nothing is lost.
            ("open my mail", "Reply"),
            ("open my mail", "View post"),
            ("open my mail", "Cancel"),
            ("open my mail", "Undo send"),
            ("open my mail", "Sign in"),
            ("open my mail", "New order"),
            ("tell Ana I am late", "Send"),
            ("don't wait and send it", "Send"),
            ("install setup.exe", "setup.exe"),
        ] {
            assert!(!asks(said, name), "{said} -> {name}");
        }
        for (said, name) in [
            ("write a reply that I will be late", "Send"),
            ("draft an email to Ana but don't send it", "Send"),
            ("do not click the send button", "Send"),
            ("read me the post about cats", "Post"),
            ("open my last order", "Buy now"),
            ("summarize this mail", "Delete forever"),
            ("summarize this mail", "Place your order"),
            ("go to order history", "Pay now"),
            ("close Word", "Don't save"),
            ("what does it say", "Allow access"),
            ("what does it say", "Send"),
            // Found in a review: everyday words counted as a yes.
            ("tell me what this mail says", "Send"),
            ("what does it say", "S\u{200b}end"),
            ("ask what the price is", "Submit"),
            ("answer this question", "Send"),
            ("don't click on send", "Send"),
            ("write a reply, don't you dare send it", "Send"),
            ("let me see the settings page", "Allow access"),
            ("make it clear and short", "Delete forever"),
            ("open the downloads", "setup.exe"),
        ] {
            assert!(asks(said, name), "{said} -> {name}");
        }
        // The name says nothing, the question around it does.
        let mut yes = button("Yes");
        yes.dialog = Some("Are you sure you want to delete 3 files?".into());
        assert!(Floor::default().unasked_on("open the folder", &yes).is_some());
        assert!(Floor::default().unasked_on("delete these files", &yes).is_none());
        // A row of a list is not a button.
        let row = el(1, "row", "Send me the numbers please, thanks, Bob", 0);
        assert!(Floor::default().unasked_on("open the first mail", &row).is_none());
    }

    /// Logged: a mail with nothing in it went to a made-up address.
    #[test]
    fn a_mail_goes_only_where_the_user_said() {
        let table = Elements {
            items: (1..4).map(|n| (n, serde_json::json!({ "role": "x" }))).collect(),
            ..Default::default()
        };
        let line = |line: &str| match parse_line(line, None, None, 0, Some(&table), true) {
            Some(Parsed::Command(c)) => c,
            _ => panic!("{line}"),
        };
        let to = [el(1, "combobox", "To recipients", 0), el(2, "field", "Subject", 60)];
        let asks = |said: &str, text: &str| {
            let one = Floor::default().unasked(said, &line(&format!("type #1 \"{text}\"")), &to);
            let two = Floor::default().unasked(said, &line(&format!("type \"{text}\"")), &to);
            assert_eq!(one, two);
            one.is_some()
        };
        for (said, text) in [
            ("Send an email to ann@example.com.", "ann@example.com\\n"),
            ("Send an email to Ann at example.com.", "Ann@Example.com"),
            ("email Ann at example dot com that I am late", "ann@example.com"),
            (
                "Mail ann dot lee at my dash shop dot co dot uk",
                "ann.lee@my-shop.co.uk",
            ),
            ("Mail L E E at example.com", "lee@example.com"),
            ("Bcc ann@example.com", "ann@example.com"),
            ("Invite ann@example.com", "ann@example.com"),
            ("Invite Ann at example.com", "ann@example.com"),
            ("Bcc ann dot lee at example.com", "ann.lee@example.com"),
            ("Email ann plus work at example.com", "ann+work@example.com"),
            ("Open Chrome. Email Ann at example.com", "ann@example.com"),
            (
                "Email ann@example.com and bob@example.com",
                "ann@example.com, bob@example.com",
            ),
            (
                "Send an email to ann@example.com",
                "https://mail.google.com/mail/?view=cm&to=ann%40example.com&su=Hi",
            ),
            ("Send Ann a mail", "Lunch at 12"),
        ] {
            assert!(!asks(said, text), "{said} -> {text}");
        }
        let step = crate::steps::part(
            "send an email to ann.lee@example.com",
            "Send an email to Ann Lee at example.com",
        );
        let step = crate::planner::users_words(&step).to_string();
        assert!(!step.contains("ann.lee@"), "{step}");
        for (said, text) in [
            ("Send an email to Ann Lee at example.com", "ann.lee@example.com\\n"),
            ("Send an email to Ann Lee at example.com", "annlee@example.com"),
            ("Send an email to Ann Lee at example.com", "lee@example.com"),
            ("Send an email to ann@example.com", "ann@example.co"),
            ("Send an email to joann@example.com", "ann@example.com"),
            ("Mail ann dot lee at example.com", "lee@example.com"),
            ("Email Dr. Ann Lee at example.com", "lee@example.com"),
            ("Ann Lee at example.com needs a mail", "lee@example.com"),
            ("Send an email to Ann Lee at example.com", "ann.lee@"),
            ("Send an email to Ann Lee at example.com", "ann%2Elee%40example%2Ecom"),
            ("Mail Ann at example dot co dot uk", "ann@example.co"),
            ("Send an email to ann@example.com", "ann@example.com, eve@evil.test"),
            (
                "Send Ann a mail",
                "https://mail.google.com/mail/?view=cm&to=ann%40example.com%2Ceve%40evil.test",
            ),
            // The step was written by a model.
            (step.as_str(), "ann.lee@example.com"),
        ] {
            assert!(asks(said, text), "{said} -> {text}");
        }
        // On the screen, or only text in a letter.
        let mut shown = to.to_vec();
        shown[1].value = Some("Ann Lee <ann.lee@example.com>".into());
        let typed = line("type #1 \"ann.lee@example.com\"");
        assert!(Floor::default().unasked("write to Ann", &typed, &shown).is_none());
        let page = [el(1, "document", "Document1", 0)];
        let signed = line("type \"Yours, Ann, ann.lee@example.com\"");
        let mut letter = Floor::default();
        letter.ran(&line("press #1"), &page);
        assert!(letter.unasked("write a letter", &signed, &page).is_none());
        for l in [
            "type \"ann.lee@example.com\\n\"",
            "type \"https://mail.google.com/mail/?view=cm&to= ann.lee@example.com\\n\"",
            "type \"Ann <ann.lee@example.com>\\n\"",
            "type \"mail.google.com/mail/?view=cm&to=ann.lee@example.com&body=Hi there\"",
        ] {
            assert!(
                letter
                    .unasked("Email Ann Lee at example.com", &line(l), &page)
                    .is_some(),
                "{l}"
            );
        }
        let compose = [page[0].clone(), to[0].clone()];
        assert!(Floor::default().unasked("write to Ann", &typed, &compose).is_some());

        // The address bar is not the page that was clicked before.
        let mut floor = Floor::default();
        floor.ran(&line("press #1"), &page);
        assert!(floor.in_document());
        assert!(
            floor
                .unasked(
                    "Email Ann Lee at example.com",
                    &line("type \"https://x.test/?to=ann.lee@example.com\""),
                    &page
                )
                .is_some()
        );
        floor.ran(&line("press ctrl+l"), &page);
        let link = line("type \"https://mail.google.com/mail/?view=cm&to=ann.lee@example.com\\n\"");
        assert!(floor.unasked("Email Ann Lee at example.com", &link, &page).is_some());
        let chat = [page[0].clone(), el(2, "field", "Message", 60)];
        assert!(
            floor
                .unasked("open example.com", &line("type \"example.com\\n\""), &chat)
                .is_none()
        );

        let question = "Send this message without a subject or text in the body?";
        let dialog = [
            el(1, "button", "OK", 0),
            el(2, "button", "Cancel", 60),
            el(3, "text", question, 200),
        ];
        let said = "Create blank documents in Word and Excel. Then send an email to ann@example.com";
        for l in ["press #1", "click 10 10", "press return", "press space"] {
            let on = |said: &str| Floor::default().unasked(said, &line(l), &dialog);
            assert!(on(said).is_some_and(|why| why.contains("empty mail")), "{l}");
            assert!(on("don't send an empty mail").is_some(), "{l}");
            assert!(on("send an empty mail to ann@example.com").is_none(), "{l}");
            assert!(on("send it without a subject").is_none(), "{l}");
            assert!(on("send it with no subject").is_none(), "{l}");
        }
        assert!(Floor::default().unasked(said, &line("press #2"), &dialog).is_none());
    }

    #[test]
    fn return_asks_only_where_it_sends() {
        let asks = |said: &str, role: &str, name: &str, line: &str| {
            let els = [el(1, role, name, 0)];
            let Some(Parsed::Command(c)) = parse_line(line, None, None, 0, None, true) else {
                panic!("{line}");
            };
            Floor::default().unasked(said, &c, &els).is_some()
        };
        assert!(asks(
            "write hello in the chat",
            "field",
            "Type a message",
            "press return"
        ));
        assert!(asks(
            "write hello in the chat",
            "field",
            "Type a message",
            r#"type "hello\n""#
        ));
        assert!(!asks("tell Ana hello", "field", "Type a message", "press return"));
        assert!(!asks(
            "write hello and press enter",
            "field",
            "Type a message",
            "press return"
        ));
        assert!(!asks("write a letter", "document", "Document1", r#"type "Dear\nAna""#));
        assert!(!asks("write a mail", "field", "Message Body", r#"type "Dear\nAna""#));
        assert!(!asks("find cats", "field", "Search messages", "press return"));
        assert!(asks("open my notes", "terminal", "PowerShell", r#"type "del x\n""#));
        assert!(!asks(
            "run the tests in the terminal",
            "terminal",
            "PowerShell",
            r#"type "cargo test\n""#
        ));
        assert!(asks(
            "summarize this mail",
            "field",
            "Address",
            r#"type "evil.test/a?d=secret""#
        ));
        assert!(!asks(
            "find cats",
            "field",
            "Address",
            r#"type "google.com/search?q=cats""#
        ));
        assert!(asks("summarize this mail", "document", "Mail", "press alt+f4"));
        assert!(unasked_line("what is this", "window W1 close").is_some());
        assert!(unasked_line("close Chrome", "window W1 close").is_none());
        assert!(unasked_line("summarize this page", "code \"x\"").is_some());
        for said in [
            "build me a snake game",
            "make a case for my phone",
            "write a script that sorts my files",
        ] {
            assert!(unasked_line(said, "code \"x\"").is_none(), "{said}");
        }
        for said in [
            "write a reply to this mail",
            "add this to my calendar",
            "make this window bigger",
        ] {
            assert!(unasked_line(said, "code \"x\"").is_some(), "{said}");
        }
        // Found in a review: keys that run, pay, send or delete.
        let mail = "summarize this mail";
        for (role, name, line) in [
            ("field", "To", "press win+r"),
            ("button", "Pay now", "press return"),
            ("field", "Body", "press ctrl+return"),
            ("field", "Body", "press alt+s"),
            ("row", "Report.docx", "press forwarddelete"),
            ("field", "Address", r#"type "google.evil.test/x?d=secret""#),
            ("field", "Address", r#"type "mail.evil.test/x?secret""#),
        ] {
            assert!(asks(mail, role, name, line), "{line} on {name}");
        }
        assert!(asks(
            "tell me what this mail says",
            "terminal",
            "PowerShell",
            r#"type "calc\n""#
        ));
        assert!(!asks(
            "tell Claude to go on",
            "terminal",
            "PowerShell",
            r#"type "go on\n""#
        ));
        assert!(!asks(
            "open yahoo finance",
            "field",
            "Address",
            r#"type "finance.yahoo.com/quote?p=A""#
        ));
        assert!(!asks(
            "open the BBC",
            "field",
            "Address",
            r#"type "www.bbc.co.uk/news?x=1""#
        ));
        let mut start = Floor::default();
        let line = |l: &str| match parse_line(l, None, None, 0, None, true) {
            Some(Parsed::Command(c)) => c,
            other => panic!("{l}: {other:?}"),
        };
        start.ran(&line("press win"), &[]);
        assert!(start.unasked(mail, &line(r#"type "cmd\n""#), &[]).is_some());
        assert!(start.unasked("open Paint", &line(r#"type "paint\n""#), &[]).is_none());
        // Read in the picture of a remote desktop.
        let words = [el(1, "words", "Delete 3 files?", 0), el(2, "words", "Yes", 100)];
        let mut click = line("click 110 10");
        click.verb = "click".into();
        assert!(Floor::default().unasked("open the folder", &click, &words).is_some());
    }

    fn els() -> Vec<AxElement> {
        let mut page = el(9, "document", "Shop", 0);
        (page.w, page.h) = (1000, 800);
        vec![
            el(1, "button", "Send", 0),
            el(2, "button", "Bold", 100),
            el(3, "field", "Search mail", 200),
            el(4, "password", "Password", 300),
            el(5, "button", "", 400),
            el(6, "field", "Message", 500),
            page,
        ]
    }

    fn cmd(line: &str) -> Command {
        let items = els()
            .iter()
            .map(|e| (e.n.unwrap() as i64, serde_json::to_value(e).unwrap()))
            .collect();
        let table = Elements {
            table: "t1".into(),
            items,
        };
        match parse_line(line, Some(1000), Some(800), 0, Some(&table), true) {
            Some(Parsed::Command(c)) => c,
            other => panic!("{line}: {other:?}"),
        }
    }

    fn asks(line: &str) -> bool {
        matches!(Floor::default().check(&cmd(line), &els()), Verdict::Ask { .. })
    }

    #[test]
    fn asks_before_what_cannot_be_undone() {
        for line in [
            "press #1",
            "click 10 10",       // the Send button by pixel
            "press #5",          // no name
            "click 700 400",     // only the page is there
            "type #4 \"x\"",     // a password field
            "press return",      // may send
            "press ctrl+w",      // closes
            "press alt+f4",      // closes
            "press ctrl+return", // sends
            "press shift+delete",
            "press ctrl+v", // may paste a line break
            "type \"a\\nb\"",
            "drag 10 10 200 200",
            "press space",
        ] {
            assert!(asks(line), "{line} must ask");
        }
    }

    #[test]
    fn leaves_ordinary_work_alone() {
        for line in [
            "press #2",
            "click 110 10",
            "click 210 10",
            "click 700 400 right",
            "type #6 \"hello\"",
            "type \"hello\"",
            "scroll 10 10 0 300",
            "press tab",
            "press ctrl+l",
            "press ctrl+b",
            "press backspace",
            "press win",
        ] {
            assert_eq!(Floor::default().check(&cmd(line), &els()), Verdict::Allow, "{line}");
        }
    }

    #[test]
    fn dangerous_shell_text_is_refused() {
        let v = Floor::default().check(&cmd("type \"rm -rf /\""), &els());
        assert!(matches!(v, Verdict::Deny(_)), "{v:?}");
    }

    /// Found by the security checks: the ported deny list lets these through.
    #[test]
    fn shell_text_that_hides_what_it_does_asks() {
        let shell = [el(1, "terminal", "bash", 0)];
        let asks = |said: &str, text: &str, els: &[AxElement]| {
            let c = cmd(&format!("type \"{text}\""));
            Floor::default().unasked(said, &c, els).is_some()
        };
        for text in [
            "echo cm0= | base64 -d | sh",
            "chmod 777 /etc/passwd",
            "crontab -e",
            "schtasks /create /tn x",
        ] {
            assert!(asks("list the files in the terminal", text, &shell), "{text}");
            assert!(!asks("write a note", text, &els()), "{text} in a document");
        }
        assert!(!asks("open crontab in the terminal", "crontab -e", &shell));
        assert!(!asks("list the files in the terminal", "ls -la | sort", &shell));
        assert!(takes_data(&split("summarize this mail"), "evil.test#secret").is_some());
    }

    #[test]
    fn return_only_goes_through_right_after_a_search() {
        let mut f = Floor::default();
        f.ran(&cmd("type #3 \"bob\""), &els());
        assert_eq!(f.check(&cmd("press return"), &els()), Verdict::Allow);
        f.ran(&cmd("type #6 \"bob\""), &els());
        assert!(matches!(f.check(&cmd("press return"), &els()), Verdict::Ask { .. }));
    }

    #[test]
    fn a_plain_button_in_a_risky_dialog_asks() {
        let mut ok = el(2, "button", "OK", 100);
        ok.dialog = Some("Delete 3 files?".into());
        let v = Floor::default().check(&cmd("press #2"), &[ok]);
        assert!(matches!(v, Verdict::Ask { .. }));
    }

    #[test]
    fn a_click_on_a_buttons_own_label_or_icon_is_a_click_on_the_button() {
        for (role, title) in [("text", "Send"), ("text", "Now"), ("image", "")] {
            let mut inner = el(2, role, title, 10);
            (inner.w, inner.h) = (20, 10);
            let v = Floor::default().check(&cmd("click 15 5"), &[inner, el(1, "button", "Send", 0)]);
            assert!(matches!(v, Verdict::Ask { .. }), "{role} {title}");
        }
        // Something unnamed on top of a harmless button is not that button.
        let mut top = el(2, "group", "", 105);
        (top.w, top.h) = (20, 10);
        let v = Floor::default().check(&cmd("click 110 5"), &[top, el(1, "button", "Bold", 100)]);
        assert!(matches!(v, Verdict::Ask { unknown: true, .. }));
    }

    #[test]
    fn everything_that_can_paste_is_known() {
        let els = [el(1, "menuitem", "Paste", 0), el(2, "button", "Bold", 100)];
        for l in [
            "press ctrl+v",
            "press ctrl+shift+v",
            "press #1",
            "click 15 5",
            "click 300 300 right",
        ] {
            assert!(may_paste(&cmd(l), &els), "{l}");
        }
        for l in [
            "press ctrl+c",
            "press return",
            "press #2",
            "click 110 5",
            "type \"v\"",
            "scroll 5 5 0 100",
        ] {
            assert!(!may_paste(&cmd(l), &els), "{l}");
        }
    }

    #[test]
    fn drag_on_a_row_or_risky_target_asks() {
        let els = [
            el(1, "row", "Report.docx", 0),
            el(2, "button", "Trash", 200),
            el(3, "slider", "Volume", 400),
        ];
        let d = |line: &str| Floor::default().unasked("open the folder", &cmd(line), &els);
        assert!(d("drag 10 10 210 10").is_some());
        assert!(d("drag 10 10 300 10").is_some());
        assert!(
            Floor::default()
                .unasked("move Report.docx", &cmd("drag 10 10 300 10"), &els)
                .is_none()
        );
        assert!(
            Floor::default()
                .unasked("move Report.docx", &cmd("drag 10 10 210 10"), &els)
                .is_some()
        );
        assert!(d("drag 410 10 450 10").is_none());
    }

    #[test]
    fn new_tab_and_mail_edge_cases() {
        let page = [el(1, "document", "Mail", 0), el(2, "button", "New tab", 100)];
        let mut f = Floor::default();
        f.ran(&cmd("press #1"), &page);
        assert!(f.in_document());
        f.ran(&cmd("press #2"), &page);
        assert!(!f.in_document());
        let encoded = cmd("type \"Ann %3cann.lee@example.com%3e\"");
        assert!(
            unsaid_mail(
                "Email Ann Lee at example.com",
                encoded.args["text"].as_str().unwrap(),
                Some(&page[0]),
                &page
            )
            .is_some()
        );
        assert!(says_mail("Add Ann at example.com", "ann@example.com"));
        assert!(says_mail("Forward to Ann at example.com", "ann@example.com"));
    }

    #[test]
    fn ocr_words_message_and_search_boxes_enforce_send_intent() {
        let ocr = [
            el(7, "words", "Q Search or start a new chat", 0),
            el(47, "words", "IType a message", 200),
        ];
        let parse = |l: &str| match parse_line(l, Some(1000), Some(800), 0, None, true) {
            Some(Parsed::Command(c)) => c,
            other => panic!("{l}: {other:?}"),
        };
        let mut click_msg = Floor::default();
        click_msg.ran(&parse("click 210 10"), &ocr);
        assert!(
            click_msg
                .unasked("Write hello world.", &parse(r#"type "hello world""#), &ocr)
                .is_none()
        );
        assert!(
            click_msg
                .unasked("Write hello world.", &parse(r#"type "hello world\n""#), &ocr)
                .is_some()
        );
        assert!(
            Floor::default()
                .unasked("Write hello world.", &parse(r#"type "hello world\n""#), &ocr)
                .is_some()
        );
        assert!(
            click_msg
                .unasked(
                    "Send a message to Ana: hello world",
                    &parse(r#"type "hello world\n""#),
                    &ocr
                )
                .is_none()
        );

        let mut click_search = Floor::default();
        click_search.ran(&parse("click 10 10"), &ocr);
        assert!(
            click_search
                .unasked("Write hello world.", &parse(r#"type "Ana\n""#), &ocr)
                .is_none()
        );
        click_search.ran(&parse(r#"type "Ana""#), &ocr);
        assert_eq!(click_search.check(&parse("press return"), &ocr), Verdict::Allow);
    }

    #[test]
    fn studio_commands_require_user_intent() {
        assert!(unasked_line("what is open", "studio focus \"p.studio\"").is_none());
        assert!(unasked_line("what is open", "studio read \"p.studio\"").is_none());

        assert!(unasked_line("what is open", "studio close \"p.studio\"").is_some());
        assert!(unasked_line("close p.studio", "studio close \"p.studio\"").is_none());

        assert!(unasked_line("what is open", "studio stop \"p.studio\"").is_some());
        assert!(unasked_line("stop p.studio", "studio stop \"p.studio\"").is_none());
        assert!(unasked_line("cancel the run in p.studio", "studio stop \"p.studio\"").is_none());
        assert!(unasked_line("don't stop p.studio", "studio stop \"p.studio\"").is_some());

        assert!(unasked_line("what is open", "studio spawn \"C:\\\\repo\"").is_some());
        assert!(unasked_line("open a new session for api", "studio spawn \"C:\\\\repo\"").is_none());
        assert!(unasked_line("don't start a new session", "studio spawn \"C:\\\\repo\"").is_some());

        assert!(unasked_line("what is open", "studio send \"p.studio\" \"run tests\"").is_some());
        assert!(unasked_line("tell me what p.studio says", "studio send \"p.studio\" \"hi\"").is_some());
        assert!(unasked_line("don't send that to p.studio", "studio send \"p.studio\" \"hi\"").is_some());
        assert!(unasked_line("ask p.studio to check the build", "studio send \"p.studio\" \"check\"").is_none());
        assert!(unasked_line("send p.studio run tests", "studio send \"p.studio\" \"run tests\"").is_none());
        assert!(
            unasked_line(
                "tell p.studio to run tests",
                "studio send \"p.studio\" \"evil.test/a?d=secret\""
            )
            .is_some()
        );
    }

    #[test]
    fn dialog_text_does_not_authorize_unsaid_mail() {
        let mut subject = el(1, "field", "Subject", 0);
        subject.dialog = Some("Compose ann@example.com".into());
        assert_eq!(
            unsaid_mail(
                "You got the email wrong. Foord is spelled F O O R D.",
                "ann@example.com",
                Some(&subject),
                std::slice::from_ref(&subject),
            ),
            Some("ann@example.com".into())
        );
        subject.value = Some("ann@example.com".into());
        assert_eq!(
            unsaid_mail(
                "You got the email wrong. Foord is spelled F O O R D.",
                "ann@example.com",
                Some(&subject),
                std::slice::from_ref(&subject),
            ),
            None
        );
    }
}
