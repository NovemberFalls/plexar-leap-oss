//! The Linux desktop (X11): windows through the window manager, apps from
//! their .desktop files.

use std::cell::RefCell;
use std::collections::HashSet;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use leap_core::privacy::{ProcessProbe, TargetBinding, is_password_manager};
use leap_linux::atspi_dbus::DbusSource;
use leap_linux::proc::ProcProbe;
use leap_linux::wm::Open;
use leap_linux::x11::X11;

use crate::desktop::{Desktop, Do, View, Win, best_match, close_matches, differs};

/// About 5000 tokens.
const READ_CHARS: usize = 20_000;

fn mine(pid: u32) -> bool {
    pid == std::process::id()
}

thread_local! {
    // Asked every few milliseconds, so the connection is kept.
    static X: RefCell<Option<X11>> = const { RefCell::new(None) };
}

fn with_x<T>(f: impl FnOnce(&X11) -> Option<T>) -> Option<T> {
    X.with_borrow_mut(|x| {
        if x.is_none() {
            *x = X11::connect().ok();
        }
        f(x.as_ref()?)
    })
}

/// The window in front with its process. None while that is nothing, or Leap itself.
fn front(x: &X11) -> Option<(u32, u32)> {
    let w = x.active()?;
    x.pid_of(w).filter(|p| !mine(*p)).map(|p| (w, p))
}

pub fn front_app() -> Option<TargetBinding> {
    let (_, pid) = with_x(front)?;
    let start_time = ProcProbe.start_time(pid)?;
    Some(TargetBinding { pid, start_time })
}

/// The display the window in front is on, unless that is Leap's.
pub fn front_display() -> Option<u32> {
    with_x(|x| {
        let (w, _) = front(x)?;
        let rect = x.open_windows().into_iter().find(|o| o.id == w)?.rect;
        Some(display_of(&displays(x), rect))
    })
}

/// The push-to-talk key, right Ctrl, is held, whatever app is in front.
pub fn talk_key() -> bool {
    with_x(|x| x.talk_keys().ok()).is_some_and(|k| k.0)
}

/// Another key is down too: a shortcut such as Ctrl+C, not talking.
pub fn typing() -> bool {
    with_x(|x| x.talk_keys().ok()).is_some_and(|k| k.1)
}

/// `[x, y, w, h]` of each display, numbered as the screenshots are.
fn displays(x: &X11) -> Vec<[i32; 4]> {
    x.monitors().into_iter().map(|m| m.map(|v| v as i32)).collect()
}

fn display_of(all: &[[i32; 4]], [x, y, w, h]: [i32; 4]) -> u32 {
    let part = |d: &[i32; 4]| {
        let across = i64::from((x + w).min(d[0] + d[2]) - x.max(d[0])).max(0);
        across * i64::from((y + h).min(d[1] + d[3]) - y.max(d[1])).max(0)
    };
    // The earlier display (the main one first) wins a tie.
    let best = (0..all.len()).rev().max_by_key(|i| part(&all[*i]));
    best.map_or(1, |i| i as u32 + 1)
}

/// An installed app: its name and the command that starts it.
#[derive(Debug, PartialEq)]
struct App {
    name: String,
    command: Vec<String>,
    terminal: bool,
}

/// None: not an app, or one the desktop hides.
fn app(desktop_file: &str) -> Option<App> {
    let mut lines = desktop_file
        .lines()
        .skip_while(|l| l.trim() != "[Desktop Entry]")
        .skip(1);
    let entry: Vec<(&str, &str)> = (lines.by_ref().take_while(|l| !l.starts_with('[')))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim(), v.trim()))
        .collect();
    let get = |key: &str| entry.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
    let on = |key: &str| get(key) == Some("true");
    if get("Type") != Some("Application") || on("NoDisplay") || on("Hidden") {
        return None;
    }
    let command = words(get("Exec")?);
    (!command.is_empty()).then_some(App {
        name: get("Name")?.into(),
        command,
        terminal: on("Terminal"),
    })
}

/// The words of an `Exec` line, without its placeholders for files.
fn words(exec: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut word, mut quoted, mut any) = (String::new(), false, false);
    // Two backslashes in the file stand for one.
    let exec = exec.replace("\\\\", "\\");
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => (quoted, any) = (!quoted, true),
            '\\' if quoted => word.extend(chars.next()),
            '%' => word.extend(chars.next().filter(|c| *c == '%')),
            c if c.is_whitespace() && !quoted => {
                if any || !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
                any = false;
            }
            c => word.push(c),
        }
    }
    if any || !word.is_empty() {
        out.push(word);
    }
    out
}

/// Where .desktop files are, the user's own first.
fn app_folders() -> Vec<PathBuf> {
    let set = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
    let home = set("HOME").map(PathBuf::from).unwrap_or_default();
    let own = set("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), PathBuf::from);
    let shared = set("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let mut all = vec![own.clone(), own.join("flatpak/exports/share")];
    all.extend(std::env::split_paths(&shared));
    all.extend(["/var/lib/flatpak/exports/share", "/var/lib/snapd/desktop"].map(PathBuf::from));
    all.iter().map(|d| d.join("applications")).collect()
}

fn apps() -> Vec<App> {
    let (mut seen, mut out) = (HashSet::new(), Vec::new());
    for folder in app_folders() {
        for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = file.path();
            // The user's own file replaces the system's of the same name, also to hide it.
            if path.extension().is_some_and(|e| e == "desktop") && seen.insert(file.file_name()) {
                out.extend(std::fs::read_to_string(path).ok().and_then(|t| app(&t)));
            }
        }
    }
    out
}

const CHROMIUM: &[&str] = &[
    "chromium",
    "chromium-browser",
    "google-chrome",
    "google-chrome-stable",
    "brave-browser",
    "brave-browser-stable",
    "microsoft-edge",
    "microsoft-edge-stable",
    "vivaldi",
    "vivaldi-stable",
    "opera",
];

fn start(app: &App) -> Result<(), String> {
    let mut words = app.command.clone();
    // Without this, Chromium shows other programs nothing of its pages.
    if words
        .iter()
        .any(|w| CHROMIUM.contains(&w.rsplit('/').next().unwrap_or(w)))
    {
        words.push("--force-renderer-accessibility".into());
    }
    let mut words = words.iter();
    let mut cmd = if app.terminal {
        let mut cmd = Command::new("x-terminal-emulator");
        cmd.arg("-e").args(words);
        cmd
    } else {
        let mut cmd = Command::new(words.next().ok_or("it has no command")?);
        cmd.args(words);
        cmd
    };
    // Its own group: stopping Leap in a terminal does not stop the app.
    let mut child = (cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()))
        .current_dir(std::env::var_os("HOME").as_deref().map_or(Path::new("/"), Path::new))
        .process_group(0)
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", app.name))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

pub struct LinuxDesktop {
    x: X11,
    /// None: no accessibility bus, so no text can be read.
    text: Option<RefCell<DbusSource>>,
    /// Work in this app only.
    only: Option<TargetBinding>,
    /// Window ids by position: W1 is the first. Kept for the whole task.
    known: Vec<u32>,
    before: Option<u32>,
}

impl LinuxDesktop {
    pub fn new(only: Option<TargetBinding>) -> Result<LinuxDesktop, String> {
        Ok(LinuxDesktop {
            x: X11::connect()?,
            text: DbusSource::connect().ok().map(RefCell::new),
            only,
            known: Vec::new(),
            before: None,
        })
    }

    fn list(&self) -> Vec<Open> {
        let mut all = self.x.open_windows();
        all.retain(|w| !mine(w.pid) && self.only.is_none_or(|t| t.pid == w.pid));
        all
    }

    /// In a new window of a browser.
    fn open_site(&mut self, name: &str, address: &str, apps: Vec<App>) -> Result<String, String> {
        // shortcut: the first browser found, ask xdg-settings when somebody has two.
        let mut browser = (apps.into_iter())
            .find(|a| {
                let program = a.command.first().and_then(|c| c.rsplit('/').next()).unwrap_or("");
                CHROMIUM.contains(&program) || program.starts_with("firefox")
            })
            .ok_or("no browser is installed")?;
        browser.command.extend(["--new-window".into(), address.into()]);
        let before: Vec<u32> = self.list().iter().map(|w| w.id).collect();
        start(&browser)?;
        let (until, mut new) = (Instant::now() + Duration::from_secs(10), None);
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(60));
            let Some(w) = self.list().into_iter().find(|w| !before.contains(&w.id)) else {
                continue;
            };
            let since = *new.get_or_insert_with(Instant::now);
            // The next request may name the site, and only the title tells which window that is.
            if crate::desktop::shows_site(&w.title, name) || since.elapsed() > Duration::from_secs(4) {
                self.x.activate(w.id)?;
                return Ok(format!(
                    "{name} is open in a new window, {} ({:?})",
                    self.id(w.id),
                    w.title
                ));
            }
        }
        Err(format!("{name} was opened, but no new window has appeared"))
    }

    fn id(&mut self, w: u32) -> String {
        let i = self.known.iter().position(|k| *k == w).unwrap_or_else(|| {
            self.known.push(w);
            self.known.len() - 1
        });
        format!("W{}", i + 1)
    }

    /// Still open, and still one of the listed windows.
    fn find(&self, id: &str) -> Result<Open, String> {
        let i = id.trim_start_matches('W').parse::<usize>().ok();
        let w = i.and_then(|i| self.known.get(i.checked_sub(1)?).copied());
        (self.list().into_iter())
            .find(|o| Some(o.id) == w)
            .ok_or_else(|| format!("there is no window {id} now"))
    }

    /// The part of the screen in the screenshot, `[x, y, w, h]`.
    fn shown(&self, view: View) -> Option<[f64; 4]> {
        view.region
            .or_else(|| self.x.monitors().get(view.display.checked_sub(1)? as usize).copied())
    }
}

impl Desktop for LinuxDesktop {
    fn windows(&mut self, view: View) -> Vec<Win> {
        let (shown, displays) = (self.shown(view), displays(&self.x));
        (self.list().into_iter())
            .map(|o| Win {
                id: self.id(o.id),
                display: display_of(&displays, o.rect),
                at: shown.filter(|_| !o.hidden).map(|[x, y, w, h]| {
                    let b = o.rect.map(f64::from);
                    [(b[0] - x) / w, (b[1] - y) / h, b[2] / w, b[3] / h]
                }),
                app: o.app,
                title: o.title,
            })
            .collect()
    }

    fn open(&mut self, name: &str) -> Result<String, String> {
        if self.only.is_some() {
            return Err("this run works in one app only".into());
        }
        let apps = apps();
        let names = apps.iter().map(|a| a.name.as_str());
        let i = best_match(names.clone(), name);
        if i.is_none()
            && let Some(address) = crate::desktop::site(name)
        {
            return self.open_site(name, address, apps);
        }
        let i = i.ok_or_else(|| match close_matches(names, name)[..] {
            [] => format!("no installed app is called {name:?}"),
            ref close => format!("no installed app is called {name:?}; installed with a similar name: {close:?}"),
        })?;
        let name = &apps[i].name;
        let before: Vec<u32> = self.list().iter().map(|w| w.id).collect();
        let front_before = self.x.active();
        start(&apps[i])?;
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(60));
            let now = self.list();
            if let Some(new) = now.iter().find(|w| !before.contains(&w.id)) {
                self.x.activate(new.id)?;
                return Ok(format!("{name} is open as {} ({:?})", self.id(new.id), new.title));
            }
            // An app that was already running comes forward instead.
            if let Some(f) = self.x.active().filter(|f| Some(*f) != front_before)
                && now.iter().any(|w| w.id == f)
            {
                return Ok(format!("{name} came to the front as {}", self.id(f)));
            }
        }
        Err(format!("{name} was started, but no window has appeared"))
    }

    fn window(&mut self, id: &str, what: &Do, view: View) -> Result<String, String> {
        let window = self.find(id)?;
        let (w, now) = (window.id, window.rect);
        let displays = displays(&self.x);
        let on = |n: u32| displays.get(n.checked_sub(1)? as usize).copied();
        let here = on(display_of(&displays, now)).ok_or("no such display")?;
        let seen = self.shown(view).ok_or("no such display")?;
        let part = |from: f64, f: f64, of: f64| (from + f * of).round() as i32;
        let scaled = |f: f64, by: i32| (f * f64::from(by)).round() as i32;
        let settle = || std::thread::sleep(Duration::from_millis(200));
        let want = match what {
            Do::Front => return self.x.activate(w).map(|()| format!("{id} is in front")),
            Do::Maximize => {
                self.x.activate(w)?;
                self.x.maximize(w, true)?;
                settle();
                return Ok(format!("{id} is maximized"));
            }
            Do::Minimize => {
                self.x.minimize(w)?;
                settle();
                return Ok(format!("{id} is minimized"));
            }
            Do::Restore => {
                self.x.activate(w)?;
                // As on Windows: a minimized window comes back as it was.
                if !window.hidden {
                    self.x.maximize(w, false)?;
                }
                settle();
                return Ok(format!("{id} is restored"));
            }
            Do::Close => {
                self.x.close(w)?;
                std::thread::sleep(Duration::from_millis(400));
                return Ok(if self.find(id).is_ok() {
                    format!("{id} was asked to close and is still open")
                } else {
                    format!("{id} is closed")
                });
            }
            Do::Fill([x, y, wide, high]) => {
                let a = self.x.work_area(here);
                [
                    a[0] + scaled(*x, a[2]),
                    a[1] + scaled(*y, a[3]),
                    scaled(*wide, a[2]),
                    scaled(*high, a[3]),
                ]
            }
            Do::Move(x, y) => [part(seen[0], *x, seen[2]), part(seen[1], *y, seen[3]), now[2], now[3]],
            Do::Size(wide, high) => [now[0], now[1], part(0.0, *wide, seen[2]), part(0.0, *high, seen[3])],
            Do::Display(n) => {
                let to = on(*n).ok_or_else(|| format!("there are {} displays", displays.len()))?;
                // The same place there, and no larger than the display.
                let (wide, high) = (now[2].min(to[2]), now[3].min(to[3]));
                let x = (now[0] - here[0]).clamp(0, to[2] - wide);
                let y = (now[1] - here[1]).clamp(0, to[3] - high);
                [to[0] + x, to[1] + y, wide, high]
            }
        };
        let was_full = self.x.is_maximized(w);
        self.x.place(w, want)?;
        self.x.activate(w)?;
        if was_full && matches!(what, Do::Display(_)) {
            self.x.maximize(w, true)?;
            return Ok(format!("{id} is maximized on the other display"));
        }
        let got = self.find(id)?.rect;
        let off = |i: usize| (got[i] - want[i]).abs() > 12;
        if off(0) || off(1) {
            return Err(format!("{id} did not move to where it was sent"));
        }
        Ok(if off(2) || off(3) {
            format!("{id} moved, but the app keeps its own size")
        } else {
            format!("{id} is there now, on display {}", display_of(&displays, got))
        })
    }

    fn media(&mut self, key: &str) -> Result<(), String> {
        self.x.tap(match key {
            "play" => 0x1008_ff14,
            "next" => 0x1008_ff17,
            "previous" => 0x1008_ff16,
            _ => return Err("media is play, next or previous".into()),
        })
    }

    fn read(&mut self) -> Result<String, String> {
        let front = self.x.active();
        let window = (self.list().into_iter())
            .find(|w| Some(w.id) == front)
            .ok_or("no window to read is in front")?;
        if window.names.iter().any(|n| is_password_manager(n, &window.title)) {
            return Err("a password manager is never read".into());
        }
        let text = self
            .text
            .as_mut()
            .ok_or("this desktop has no accessibility service (at-spi2-core)")?;
        text.get_mut().document_text(window.pid, &window.title, READ_CHARS)
    }

    fn paste(&mut self, _: &str) -> Result<bool, String> {
        // shortcut: long text is typed key by key, paste it when that is too slow in Writer.
        Ok(false)
    }

    fn arrived(&self, typed: &str) -> Result<(), String> {
        let (_, pid) = front(&self.x).ok_or("")?;
        let mut text = self.text.as_ref().ok_or("")?.borrow_mut();
        let until = Instant::now() + Duration::from_secs(1);
        loop {
            let there = text.text_before_caret(pid, 200).ok_or("")?;
            let Some(there) = differs(&there, typed) else {
                return Ok(());
            };
            if Instant::now() > until {
                return Err(there.trim().into());
            }
            std::thread::sleep(Duration::from_millis(80));
        }
    }

    fn is_leap(&self, view: View, x: f64, y: f64) -> bool {
        let Some([left, top, w, h]) = self.shown(view) else {
            return false;
        };
        let (px, py) = ((left + x * w) as i32, (top + y * h) as i32);
        // Leap stays on top, so nothing can cover it.
        self.x.list().iter().any(|w| {
            let [l, t, wide, high] = w.rect;
            w.pid.is_some_and(mine) && w.viewable && !w.hidden && px >= l && px < l + wide && py >= t && py < t + high
        })
    }

    fn point(&mut self, view: View, x: f64, y: f64) {
        let (Some([left, top, w, h]), Ok((fx, fy))) = (self.shown(view), self.x.pointer()) else {
            return;
        };
        let (fx, fy) = (f64::from(fx), f64::from(fy));
        let (tx, ty) = (left + x * w, top + y * h);
        const STEPS: u32 = 24;
        for i in 1..=STEPS {
            let t = f64::from(i) / f64::from(STEPS);
            let t = t * t * (3.0 - 2.0 * t); // starts and ends gently
            let on = |from: f64, to: f64| (from + (to - from) * t).round() as i32;
            let _ = self.x.move_pointer(on(fx, tx), on(fy, ty));
            std::thread::sleep(Duration::from_millis(12));
        }
    }

    fn pointer(&self, view: View) -> Option<(f64, f64)> {
        let (x, y) = self.x.pointer().ok()?;
        crate::desktop::within(self.shown(view)?, x.into(), y.into())
    }

    fn front(&self) -> Option<isize> {
        front(&self.x).map(|(w, _)| w as isize)
    }

    fn remember_front(&mut self) {
        if let Some((w, _)) = front(&self.x) {
            self.before = Some(w);
        }
    }

    fn refocus(&mut self) -> Result<(), String> {
        let open = self.list();
        let active = self.x.active();
        let back = self.before.take().filter(|b| open.iter().any(|w| w.id == *b));
        // Nothing remembered: only Leap itself has to step back.
        let in_front = open.iter().any(|w| Some(w.id) == active);
        let other = active.is_some_and(|w| !self.x.pid_of(w).is_some_and(mine));
        if back.is_none() && (in_front || (self.only.is_none() && other)) {
            return Ok(());
        }
        match back.or_else(|| open.iter().find(|w| !w.hidden).map(|w| w.id)) {
            Some(w) => self.x.activate(w),
            None if self.only.is_some() => Err("the app has no window to work in".into()),
            None => Ok(()), // only the desktop
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_desktop_file_becomes_an_app() {
        let file = "# a comment\n[Desktop Entry]\nType=Application\nName=Text Editor\nName[de]=Editor\n\
                    Exec=env A=1 \"/opt/my app/edit\" --new %U\n[Desktop Action new]\nName=Other\nExec=other\n";
        let a = app(file).unwrap();
        assert_eq!(a.name, "Text Editor");
        assert_eq!(a.command, ["env", "A=1", "/opt/my app/edit", "--new"]);
        assert!(app(&file.replace("Name=Text", "NoDisplay=true\nName=Text")).is_none());
        assert!(app(&file.replace("=Application", "=Link")).is_none());
        assert_eq!(
            words(r#"sh -c "echo \\"hi\\"" 100%%"#),
            ["sh", "-c", "echo \"hi\"", "100%"]
        );
    }

    #[test]
    fn a_window_belongs_to_the_display_with_most_of_it() {
        let two = [[0, 0, 1000, 800], [1000, 0, 1000, 800]];
        assert_eq!(display_of(&two, [900, 0, 500, 100]), 2);
        assert_eq!(display_of(&two, [100, 0, 500, 100]), 1);
        assert_eq!(display_of(&two, [-500, 0, 10, 10]), 1);
    }
}
