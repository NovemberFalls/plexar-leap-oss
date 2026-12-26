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

pub struct Floor {
    rules: Rules,
    /// The last text went into a one-line search or address field, so Return
    /// after it only searches.
    searching: bool,
}

impl Default for Floor {
    fn default() -> Self {
        Floor {
            rules: Rules::new(Platform::host()),
            searching: false,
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

    /// Why a click on it needs a yes, by its name.
    pub fn risky(&self, e: &AxElement) -> Option<String> {
        match self.target(Some(e)) {
            Verdict::Ask { why, unknown: false } if !container(e) => Some(why),
            _ => None,
        }
    }

    /// Call after a line ran.
    pub fn ran(&mut self, c: &Command, els: &[AxElement]) {
        self.rules.note_ran(&to_rule(c));
        self.searching = match c.verb.as_str() {
            "el_type" => {
                let n = c.int("el");
                els.iter()
                    .find(|e| e.n.map(i64::from) == Some(n))
                    .is_some_and(|e| matches!(e.role.as_str(), "field" | "combobox") && has(&words(e), SEARCH))
            }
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
}
