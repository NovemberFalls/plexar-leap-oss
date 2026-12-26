//! "Remind me in ten minutes to call Sam": the system shows it, so it also comes
//! when Leap is closed.

/// How long, in seconds, and the words of it, as in "ten minutes"; then the words after it.
fn wait<'a, 'b>(words: &'b [&'a str]) -> Option<(u64, String, &'b [&'a str])> {
    const NUMBERS: [(&str, u64); 21] = [
        ("a", 1),
        ("an", 1),
        ("one", 1),
        ("two", 2),
        ("three", 3),
        ("four", 4),
        ("five", 5),
        ("six", 6),
        ("seven", 7),
        ("eight", 8),
        ("nine", 9),
        ("ten", 10),
        ("eleven", 11),
        ("twelve", 12),
        ("fifteen", 15),
        ("twenty", 20),
        ("thirty", 30),
        ("forty", 40),
        ("forty-five", 45),
        ("fifty", 50),
        ("sixty", 60),
    ];
    let low: Vec<String> = (words.iter().take(3))
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase())
        .collect();
    if low == ["half", "an", "hour"] {
        return Some((1800, "half an hour".into(), &words[3..]));
    }
    // "20-minute" is one word, "forty-five" is one number.
    let (number, unit, used) = match low.first()?.rsplit_once('-') {
        Some((n, u)) if u.starts_with("min") || u.starts_with("sec") || u.starts_with("hour") => (n, u, 1),
        _ => (low[0].as_str(), low.get(1)?.as_str(), 2),
    };
    let n = (number.parse().ok()).or_else(|| NUMBERS.iter().find(|x| x.0 == number).map(|x| x.1))?;
    let each = match unit {
        "second" | "seconds" => 1,
        "minute" | "minutes" => 60,
        "hour" | "hours" => 3600,
        "day" | "days" => 86400,
        _ => return None,
    };
    let seconds = n.checked_mul(each).filter(|s| (1..=365 * 86400).contains(s))?;
    Some((seconds, format!("{number} {unit}"), &words[used..]))
}

/// Seconds, how long that is in words, and what to say then. None: something for the planner,
/// such as a time of day.
pub fn parse(said: &str) -> Option<(u64, String, String)> {
    let words: Vec<&str> = said.split_whitespace().collect();
    let low: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let is = |from: usize, want: &[&str]| low.get(from..from + want.len()).is_some_and(|l| l == want);
    let text = |w: &[&str]| w.join(" ").trim_end_matches(['.', ',', '!']).to_string();
    if is(0, &["remind", "me", "in"]) {
        let (s, long, rest) = wait(&words[3..])?;
        let rest = match rest.first().map(|w| w.to_lowercase()).as_deref() {
            Some("to" | "that" | "about") => text(&rest[1..]),
            None => "Time is up".into(),
            _ => return None,
        };
        return (!rest.is_empty()).then_some((s, long, rest));
    }
    if is(0, &["remind", "me", "to"]) {
        let at = low.iter().rposition(|w| w == "in").filter(|at| *at > 3)?;
        let (s, long, rest) = wait(&words[at + 1..])?;
        return rest.is_empty().then(|| (s, long, text(&words[3..at])));
    }
    let timer = "Time is up".to_string();
    if is(0, &["set", "a", "timer", "for"]) {
        let (s, long, rest) = wait(&words[4..])?;
        return rest.is_empty().then_some((s, long, timer));
    }
    if is(0, &["set", "a"]) {
        let (s, long, rest) = wait(&words[2..])?;
        return (text(rest).to_lowercase() == "timer").then_some((s, long, timer));
    }
    None
}

#[cfg(windows)]
pub use win::set;

#[cfg(windows)]
mod win {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::DateTime;
    use windows::UI::Notifications::{
        NotificationSetting, ScheduledToastNotification, ToastNotification, ToastNotificationManager,
    };
    use windows::core::{HSTRING, Result};

    /// The installer gives the Start menu shortcut this name: `identifier` in tauri.conf.json.
    const APP: &str = "dev.plexar.leap";

    /// Show `text` after so many seconds.
    pub fn set(seconds: u64, text: &str) -> std::result::Result<(), String> {
        match schedule(APP, seconds, text) {
            Ok(true) => Ok(()),
            Ok(false) => Err("Turn on notifications for Plexar Leap in Windows Settings, then ask again".into()),
            Err(e) => Err(format!("Windows did not take the reminder: {}", e.message())),
        }
    }

    fn toast(kind: &str, text: &str) -> Result<XmlDocument> {
        let text = text.replace('&', "&amp;").replace('<', "&lt;");
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(format!(
            "<toast {kind}><visual><binding template=\"ToastGeneric\"><text>{text}</text></binding></visual><actions>\
             <action activationType=\"system\" arguments=\"dismiss\" content=\"\"/></actions></toast>"
        )))?;
        Ok(doc)
    }

    /// False: the user turned Leap's notifications off.
    fn schedule(app: &str, seconds: u64, text: &str) -> Result<bool> {
        let sender = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app))?;
        // Windows silently drops what is scheduled by an app that never showed anything.
        if sender.Setting().is_err() {
            sender.Show(&ToastNotification::CreateToastNotification(&toast(
                "",
                "Reminders are on",
            )?)?)?;
            for _ in 0..30 {
                if sender.Setting().is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        if sender.Setting()? != NotificationSetting::Enabled {
            return Ok(false);
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let at = now + Duration::from_secs(seconds + 11_644_473_600); // Windows counts from 1601
        let when = DateTime {
            UniversalTime: (at.as_nanos() / 100) as i64,
        };
        let doc = toast("scenario=\"reminder\"", text)?;
        sender.AddToSchedule(&ScheduledToastNotification::CreateScheduledToastNotification(
            &doc, when,
        )?)?;
        Ok(true)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// `LEAP_TOAST_APP`: a name under `HKCU\\Software\\Classes\\AppUserModelId` that never showed anything.
        #[test]
        #[ignore = "shows notifications"]
        fn windows_shows_the_first_one_too() {
            let app = std::env::var("LEAP_TOAST_APP").unwrap();
            assert!(schedule(&app, 5, "a test of Leap <1 & 2>, ignore it").unwrap());
            let past = ToastNotificationManager::History().unwrap();
            let id = HSTRING::from(&app);
            let shown = || past.GetHistoryWithId(&id).unwrap().Size().unwrap();
            let before = shown();
            std::thread::sleep(Duration::from_secs(10));
            let after = shown();
            past.ClearWithId(&id).unwrap();
            assert_eq!((before, after), (1, 2));
        }
    }
}

/// Show `text` after so many seconds: a timer of the user's systemd shows it.
/// It is lost when the computer restarts.
#[cfg(target_os = "linux")]
pub fn set(seconds: u64, text: &str) -> Result<(), String> {
    let done = std::process::Command::new("systemd-run")
        .args(["--user", "--collect", &format!("--on-active={seconds}")])
        .args([
            "--timer-property=AccuracySec=1s",
            "notify-send",
            "--app-name=Plexar Leap",
        ])
        .args(["--urgency=critical", "--", text])
        .output()
        .map_err(|e| format!("reminders need systemd: {e}"))?;
    if done.status.success() {
        return Ok(());
    }
    let why = String::from_utf8_lossy(&done.stderr);
    Err(format!("the reminder was not taken: {}", why.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_knows_how_long_and_what() {
        for (said, want) in [
            ("Remind me in ten minutes to call Sam.", Some((600, "call Sam"))),
            (
                "remind me to check the oven in 20 minutes.",
                Some((1200, "check the oven")),
            ),
            (
                "Remind me in half an hour that the shop closes",
                Some((1800, "the shop closes")),
            ),
            ("Remind me in an hour", Some((3600, "Time is up"))),
            ("Set a timer for 5 minutes.", Some((300, "Time is up"))),
            ("Set a five minute timer.", Some((300, "Time is up"))),
            ("Set a 20-minute timer", Some((1200, "Time is up"))),
            ("Remind me in forty-five minutes to leave", Some((2700, "leave"))),
            // These are for the planner.
            ("Remind me at 5 to call Sam", None),
            ("Remind me to put milk in the fridge", None),
            ("Remind me in ten minutes and open Chrome", None),
            ("Remind me in 0 minutes to go", None),
            ("Remind me in 99999999999999999999 hours to go", None),
            ("Remind me in", None),
            ("Set a", None),
            ("Set a reminder", None),
            ("", None),
        ] {
            let got = parse(said).map(|(s, _, t)| (s, t));
            assert_eq!(got, want.map(|(s, t): (u64, &str)| (s, t.to_string())), "{said}");
        }
    }
}
