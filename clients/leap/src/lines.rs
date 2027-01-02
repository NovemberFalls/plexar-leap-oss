//! Planners sometimes break the line inside quoted text. The parser takes one
//! line per command, so such text is put back on one line, with `\n` in it.

/// One `type` line holds this much: 20 ms per character must fit in the
/// engine's wait for a line, and the parser refuses more than 2000.
const PIECE: usize = 1000;

/// The commands that are whole now. Unfinished text stays in `held`.
pub fn commands(held: &mut String, line: String) -> Vec<String> {
    // The parser runs a line when it sees the end of it.
    let whole = |l: String| format!("{}\n", l.trim_end());
    join(held, line).into_iter().map(whole).collect()
}

/// A long `type` line as several, which together type the same.
pub fn pieces(line: String) -> Vec<String> {
    let whole = line.trim();
    let parts = whole
        .find('"')
        .filter(|_| whole.starts_with("type ") && ends_quote(whole));
    let Some(start) = parts.filter(|_| whole.chars().count() > PIECE) else {
        return vec![line];
    };
    let (head, text) = (&whole[..=start], &whole[start + 1..whole.len() - 1]);
    let (mut out, mut piece, mut escaped) = (Vec::new(), String::new(), false);
    let mut size = 0;
    for c in text.chars() {
        piece.push(c);
        size += 1;
        escaped = c == '\\' && !escaped;
        // Between words when there are any, and never inside `\n`.
        if !escaped && (size >= PIECE || (size >= PIECE - 100 && c == ' ')) {
            out.push(format!("{head}{}\"\n", std::mem::take(&mut piece)));
            size = 0;
        }
    }
    if !piece.is_empty() {
        out.push(format!("{head}{piece}\"\n"));
    }
    out
}

fn join(held: &mut String, line: String) -> Vec<String> {
    if held.is_empty() {
        if opens(&line) {
            *held = line;
            return Vec::new();
        }
        return vec![line];
    }
    // The quote was forgotten: what follows must not end up in the text.
    if is_command(&line) {
        return vec![std::mem::take(held), line];
    }
    held.truncate(held.trim_end().len());
    held.push_str("\\n");
    held.push_str(line.trim_end());
    if ends_quote(&line) {
        vec![std::mem::take(held)]
    } else {
        Vec::new()
    }
}

/// Text that starts with a quote and has no other one.
fn opens(line: &str) -> bool {
    let Some((verb, rest)) = line.trim_start().split_once(' ') else {
        return false;
    };
    let rest = rest.trim_start();
    if verb == "studio" {
        let Some(after_send) = rest.strip_prefix("send ") else {
            return false;
        };
        let Some(after_open) = after_send.trim_start().strip_prefix('"') else {
            return false;
        };
        let Some(end_session) = quotes(after_open).next() else {
            return false;
        };
        let prompt = after_open[end_session + 1..].trim_start();
        return prompt.strip_prefix('"').is_some_and(|t| !quotes(t).any(|_| true));
    }
    let field = rest.strip_prefix('#').filter(|_| verb == "type");
    let text = field.map_or(rest, |r| {
        r.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start()
    });
    ["type", "say", "done"].contains(&verb) && text.strip_prefix('"').is_some_and(|t| !quotes(t).any(|_| true))
}

fn ends_quote(line: &str) -> bool {
    let line = line.trim_end();
    quotes(line).last().is_some_and(|i| i + 1 == line.len())
}

/// Where the quotes are that have no backslash.
fn quotes(text: &str) -> impl Iterator<Item = usize> {
    let mut escaped = false;
    text.char_indices().filter_map(move |(i, c)| {
        let quote = c == '"' && !escaped;
        escaped = c == '\\' && !escaped;
        quote.then_some(i)
    })
}

fn is_command(line: &str) -> bool {
    let Some((verb, rest)) = line.trim().split_once(' ') else {
        return false;
    };
    let rest = rest.trim_start();
    match verb {
        "press" => !rest.contains(' '),
        "window" => rest
            .strip_prefix('W')
            .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())),
        "open" | "say" | "done" | "stock" | "stats" | "data" => rest.starts_with('"'),
        "chart" => rest.starts_with('{'),
        "captions" => rest.starts_with('"') || rest == "stop",
        "play" => ["react ", "aim ", "repeat "].iter().any(|k| rest.starts_with(k)),
        "studio" => ["focus ", "send ", "read ", "stop ", "spawn ", "close "]
            .iter()
            .any(|k| rest.starts_with(k)),
        "type" => rest.starts_with(['"', '#']),
        "click" | "double" | "move" | "drag" | "scroll" | "stroke" | "grid" | "checks" | "wait" => {
            rest.starts_with(|c: char| c.is_ascii_digit())
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(reply: &str) -> Vec<String> {
        let mut held = String::new();
        let mut out: Vec<String> = (reply.split_inclusive('\n'))
            .flat_map(|l| join(&mut held, l.into()))
            .collect();
        out.extend((!held.is_empty()).then_some(held));
        out.iter().map(|l| l.trim_end().to_string()).collect()
    }

    #[test]
    fn text_over_several_lines_becomes_one_command() {
        assert_eq!(
            all("press ctrl+end\ntype \"\nOil fell.\r\n\nHe said \"no\" twice.\nTech rose.\"\npress return\n"),
            [
                "press ctrl+end",
                r#"type "\nOil fell.\n\nHe said "no" twice.\nTech rose.""#,
                "press return"
            ]
        );
        assert_eq!(all("type #12 \"a\nb\""), [r##"type #12 "a\nb""##]);
        assert_eq!(
            all("say \"one line\"\ndone \"ok\""),
            ["say \"one line\"", "done \"ok\""]
        );
    }

    #[test]
    fn long_text_is_typed_in_pieces_and_nothing_is_lost() {
        for text in ["word \\n".repeat(400), "\\n".repeat(1500), "\u{e9}".repeat(2500)] {
            let out = pieces(format!("type #3 \"{text}\"\n"));
            assert!(out.len() > 2 && out.iter().all(|l| l.chars().count() <= PIECE + 12));
            let typed: String = (out.iter())
                .map(|l| l.strip_prefix("type #3 \"").unwrap().strip_suffix("\"\n").unwrap())
                .collect();
            assert_eq!(typed, text);
            assert!(out.iter().all(|l| ends_quote(l)));
        }
    }

    #[test]
    fn a_forgotten_quote_does_not_swallow_the_next_command() {
        assert_eq!(all("type \"abc\npress return\n"), ["type \"abc", "press return"]);
        assert_eq!(all("type \"abc\ndef"), [r#"type "abc\ndef"#]);
        assert_eq!(
            all("studio send \"p.studio\" \"line 1\nline 2\"\n"),
            [r#"studio send "p.studio" "line 1\nline 2""#]
        );
        assert_eq!(
            all("studio send \"p.studio\" \"line 1\nstudio focus \"other\"\n"),
            ["studio send \"p.studio\" \"line 1", "studio focus \"other\""]
        );
    }
}
