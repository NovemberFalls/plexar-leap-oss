//! Puts right what speech recognition misheard: a name that is spelled out letter by letter, and a spoken mail address.

/// What was said, with the spelled name in place of the misheard one and a spoken mail address written as one.
pub fn correct(said: &str) -> String {
    addresses(&spelled(said))
}

/// The words, at the odd places, and what is between them, at the even ones. "ford-it.com" has the word "ford".
fn pieces(said: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    for c in said.chars() {
        let in_word = out.len() % 2 == 0;
        if c.is_alphabetic() != in_word {
            out.push(String::new());
        }
        out.last_mut().unwrap().push(c);
    }
    out
}

/// How many letters to change, add or leave out to get from one word to the other.
fn distance(a: &str, b: &str) -> usize {
    let mut row: Vec<usize> = (0..=b.chars().count()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut corner = i;
        row[0] = i + 1;
        for (j, y) in b.chars().enumerate() {
            let swap = corner + usize::from(x != y);
            corner = row[j + 1];
            row[j + 1] = swap.min(corner + 1).min(row[j] + 1);
        }
    }
    row[row.len() - 1]
}

/// What stands between a name and its spelling: "Ford, which is F-O-O-R-D", "at ford-it.com, last name F-O-O-R-D".
const EXPLAINS: &[&str] = &[
    "which", "is", "that", "s", "it", "its", "spelled", "spelt", "spelling", "written", "like", "with", "as", "in",
    "and", "his", "her", "their", "my", "the", "last", "first", "family", "name", "surname", "domain", "com", "net",
    "org", "co", "de", "i", "mean",
];

fn spelled(said: &str) -> String {
    let mut p = pieces(said);
    let letter = |w: &str| w.chars().count() == 1;
    let mut next = 1;
    while next < p.len() {
        let (start, mut end) = (next, next);
        while letter(&p[end])
            && end + 2 < p.len()
            && matches!(p[end + 1].as_str(), "-" | "." | " ")
            && letter(&p[end + 2])
        {
            end += 2;
        }
        next = end + 2;
        let words: Vec<String> = p.iter().skip(1).step_by(2).map(|w| w.to_lowercase()).collect();
        let (first, last) = (start / 2, end / 2);
        let name = words[first..=last].concat();
        if last - first < 2 {
            continue;
        }
        // The nearest word that is not part of "his last name is ..., which is": the spelling explains only that one.
        let Some(at) = (0..first).rev().find(|i| !EXPLAINS.contains(&words[*i].as_str())) else {
            continue;
        };
        let misheard = words[at].clone();
        let name_len = name.chars().count();
        let max_dist = if name_len <= 4 { 1 } else { 2 };
        let min_suf = name_len.saturating_sub(1).max(3);
        let name_first = name.chars().next();
        // Also fix a matching surname suffix in a compound email local-part (e.g. "annaford@..."),
        // even when speech recognition already heard the standalone word as spelled ("Foord is spelled F O O R D").
        if !words.contains(&name) || (misheard == name && name_len >= 4) {
            for (i, w) in words.iter().enumerate() {
                let is_mail_local = p.get(i * 2 + 2).is_some_and(|sep| sep.starts_with('@'));
                if !is_mail_local || w.ends_with(&name) {
                    continue;
                }
                let cut = w.char_indices().find_map(|(byte, ch)| {
                    let suf = &w[byte..];
                    let suf_len = suf.chars().count();
                    let ok = suf_len >= min_suf
                        && Some(ch) == name_first
                        && distance(suf, &name) > 0
                        && distance(suf, &name) <= max_dist
                        && (misheard == name || suf == misheard);
                    ok.then_some(byte)
                });
                if let Some(byte) = cut {
                    let word = &mut p[i * 2 + 1];
                    let upper = word[byte..].chars().next().is_some_and(char::is_uppercase);
                    let mut letters = name.chars();
                    let repl = if upper {
                        letters
                            .next()
                            .into_iter()
                            .flat_map(char::to_uppercase)
                            .chain(letters)
                            .collect()
                    } else {
                        name.clone()
                    };
                    word.replace_range(byte.., &repl);
                }
            }
        }
        // The name is there as it is spelled, so one that is only like it is somebody else.
        if words.contains(&name) {
            continue;
        }
        // Short names are close to many words, and a capital that begins a sentence tells nothing: "Use U.S.A. settings".
        let short = last - first == 2;
        if misheard.chars().count() < 3
            || misheard.chars().next() != name_first
            || distance(&misheard, &name) > max_dist
            || (short
                && (!p[at * 2 + 1].starts_with(char::is_uppercase) || at == 0 || p[at * 2].contains(['.', '!', '?'])))
        {
            continue;
        }
        for (i, _) in words.iter().enumerate().filter(|(_, w)| *w == &misheard) {
            let word = &mut p[i * 2 + 1];
            let mut letters = name.chars();
            *word = if word.starts_with(char::is_uppercase) {
                letters
                    .next()
                    .into_iter()
                    .flat_map(char::to_uppercase)
                    .chain(letters)
                    .collect()
            } else {
                name.clone()
            };
        }
    }
    p.concat()
}

fn addresses(said: &str) -> String {
    let is_mail = |w: &str| matches!(w.to_lowercase().as_str(), "mail" | "email");
    if !pieces(said).iter().any(|w| is_mail(w)) {
        return said.into();
    }
    let (mut out, mut rest) = (String::new(), said);
    while let Some((before, after)) = rest.split_once(" at ") {
        out.push_str(before);
        let end = after
            .find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '.'))
            .unwrap_or(after.len());
        let domain = after[..end].trim_end_matches('.');
        let ahead = out.trim_end_matches(char::is_alphabetic).len();
        let name = out[ahead..].to_string();
        let to = out[..ahead]
            .trim_end_matches(|c: char| !c.is_alphanumeric())
            .rsplit(|c: char| !c.is_alphabetic())
            .next()
            .unwrap_or("");
        if name.starts_with(char::is_uppercase)
            && (to.eq_ignore_ascii_case("to") || is_mail(to))
            && domain.contains('.')
            && !domain.starts_with('.')
            && !domain.contains("..")
            // "exämple.com" is not a domain that ends after "ex".
            && !after[end..].starts_with(char::is_alphanumeric)
        {
            out.truncate(ahead);
            out.push_str(&format!("{}@{domain}", name.to_lowercase()));
            rest = &after[domain.len()..];
        } else {
            out.push_str(" at ");
            rest = after;
        }
    }
    out + rest
}
