//! The desktop as a whole: which windows are open, moving and sizing them, and
//! starting apps. The planner writes `open "name"` and `window W1 ...`.

#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    Front,
    Maximize,
    Minimize,
    Restore,
    Close,
    /// A half of the display (or its middle), as `[x, y, w, h]` fractions.
    Fill([f64; 4]),
    /// Top-left corner and size, as fractions of the screenshot.
    Move(f64, f64),
    Size(f64, f64),
    Display(u32),
}

/// What the screenshot shows: a whole display, or part of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct View {
    pub display: u32,
    /// `[x, y, w, h]` in screen pixels, when it is not the whole display.
    pub region: Option<[f64; 4]>,
}

/// One open window, as the planner sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Win {
    pub id: String,
    pub app: String,
    pub title: String,
    pub display: u32,
    /// `[x, y, w, h]` as fractions of the screenshot; None while minimized.
    pub at: Option<[f64; 4]>,
}

pub trait Desktop: Send {
    /// Open windows, the front one first.
    fn windows(&mut self, view: View) -> Vec<Win>;
    /// Start an installed app and wait for its window. Ok: what happened.
    fn open(&mut self, name: &str) -> Result<String, String>;
    fn window(&mut self, id: &str, what: &Do, view: View) -> Result<String, String>;
    /// Press a music key: play (or pause), next or previous.
    fn media(&mut self, key: &str) -> Result<(), String>;
    /// All the text of the page or document in front.
    fn read(&mut self) -> Result<String, String>;
    /// Paste text into the document in front. Ok(false): type it instead.
    fn paste(&mut self, text: &str) -> Result<bool, String>;
    /// Whether text just typed stands before the cursor. Err: what stands
    /// there instead, empty when that cannot be told.
    fn arrived(&self, typed: &str) -> Result<(), String>;
    /// The point (fractions of the screenshot) is on Leap's own window.
    fn is_leap(&self, view: View, x: f64, y: f64) -> bool;
    /// Glide the pointer to a point (fractions of the screenshot), so the user
    /// sees where Leap is about to act.
    fn point(&mut self, view: View, x: f64, y: f64);
    /// Where the mouse pointer is (fractions of the screenshot). None: on another display, or unknown.
    fn pointer(&self, _: View) -> Option<(f64, f64)> {
        None
    }
    /// The window in front. None while that is nothing, or Leap itself.
    fn front(&self) -> Option<isize>;
    /// Remember the window in front, before a question takes the focus.
    fn remember_front(&mut self);
    /// Give the focus back to the app being worked in.
    fn refocus(&mut self) -> Result<(), String>;
}

/// A point of the desktop as fractions of `area` (left, top, width, height). None: outside it.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
pub(crate) fn within([left, top, w, h]: [f64; 4], x: i32, y: i32) -> Option<(f64, f64)> {
    let (x, y) = ((f64::from(x) - left) / w, (f64::from(y) - top) / h);
    ((0.0..1.0).contains(&x) && (0.0..1.0).contains(&y)).then_some((x, y))
}

/// `open "name"`: the name.
pub fn parse_open(line: &str) -> Option<&str> {
    let name = line.strip_prefix("open ")?.trim().trim_matches(['"', '\'']).trim();
    (!name.is_empty()).then_some(name)
}

/// `window W1 ...` with X, Y, W and H in a screenshot of `size`.
pub fn parse_window(line: &str, size: [f64; 2]) -> Result<(String, Do), String> {
    let mut words = line.split_whitespace().skip(1);
    let id = words
        .next()
        .ok_or("name a window, e.g. window W1 front")?
        .to_uppercase();
    let verb = words.next().ok_or("say what to do with it, e.g. window W1 left")?;
    let nums: Vec<f64> = words
        .map(|w| w.parse::<f64>().ok().filter(|n| n.is_finite()))
        .collect::<Option<_>>()
        .ok_or("only numbers may follow")?;
    let two = |what: &str| match nums[..] {
        [a, b] => Ok((a / size[0], b / size[1])),
        _ => Err(format!("{verb} needs {what}")),
    };
    let what = match verb {
        "front" => Do::Front,
        "maximize" => Do::Maximize,
        "minimize" => Do::Minimize,
        "restore" => Do::Restore,
        "close" => Do::Close,
        "left" => Do::Fill([0.0, 0.0, 0.5, 1.0]),
        "right" => Do::Fill([0.5, 0.0, 0.5, 1.0]),
        "top" => Do::Fill([0.0, 0.0, 1.0, 0.5]),
        "bottom" => Do::Fill([0.0, 0.5, 1.0, 0.5]),
        "center" => Do::Fill([0.2, 0.15, 0.6, 0.7]),
        "move" => two("X Y").map(|(x, y)| Do::Move(x, y))?,
        "size" => match two("W H")? {
            (w, h) if w > 0.0 && h > 0.0 => Do::Size(w, h),
            _ => return Err("a window needs a width and a height".into()),
        },
        "display" => match nums[..] {
            [n] if n >= 1.0 => Do::Display(n as u32),
            _ => return Err("display needs a number".into()),
        },
        _ => return Err(format!("window has no {verb:?}")),
    };
    Ok((id, what))
}

/// The installed app `want` means: the same name, else the shortest one that
/// starts with it, else the shortest one with all its words.
pub fn best_match<'a>(names: impl Iterator<Item = &'a str> + Clone, want: &str) -> Option<usize> {
    let want = want.trim().to_lowercase();
    let want = want.strip_suffix(".exe").unwrap_or(&want);
    let find = |ok: &dyn Fn(&str) -> bool| {
        names
            .clone()
            .enumerate()
            .filter(|(_, n)| ok(&n.to_lowercase()))
            .min_by_key(|(_, n)| n.len())
            .map(|(i, _)| i)
    };
    // "Uninstall Foo" sits in the Start menu next to "Foo".
    let safe = |n: &str| !n.contains("uninstall") || want.contains("uninstall");
    find(&|n| n == want)
        .or_else(|| find(&|n| safe(n) && n.starts_with(want)))
        .or_else(|| find(&|n| safe(n) && want.split_whitespace().all(|w| n.contains(w))))
}

/// Websites people open by name. Each gets a window of its own: as a tab it could not stand beside another one.
const SITES: &[(&str, &str)] = &[
    ("gmail", "https://mail.google.com/"),
    ("google mail", "https://mail.google.com/"),
    ("google", "https://www.google.com/"),
    ("google calendar", "https://calendar.google.com/"),
    ("google docs", "https://docs.google.com/"),
    ("google drive", "https://drive.google.com/"),
    ("google maps", "https://maps.google.com/"),
    ("youtube", "https://www.youtube.com/"),
    ("linkedin", "https://www.linkedin.com/"),
    ("facebook", "https://www.facebook.com/"),
    ("instagram", "https://www.instagram.com/"),
    ("reddit", "https://www.reddit.com/"),
    ("twitter", "https://x.com/"),
    ("amazon", "https://www.amazon.com/"),
    ("netflix", "https://www.netflix.com/"),
    ("github", "https://github.com/"),
    ("wikipedia", "https://www.wikipedia.org/"),
    ("yahoo finance", "https://finance.yahoo.com/"),
    ("chatgpt", "https://chatgpt.com/"),
    ("claude", "https://claude.ai/"),
];

/// The address of a website with that name.
pub fn site(name: &str) -> Option<&'static str> {
    let name = name.trim().to_lowercase();
    SITES.iter().find(|s| s.0 == name).map(|s| s.1)
}

/// A browser window with this title shows the website of that name: "(3) Feed | LinkedIn - Google Chrome".
pub fn shows_site(title: &str, name: &str) -> bool {
    let (title, name) = (title.to_lowercase(), name.trim().to_lowercase());
    let mut parts: Vec<&str> = title
        .split(['|', '\u{2014}'])
        .flat_map(|p| p.split(" - "))
        .map(str::trim)
        .collect();
    let browser = parts.pop().unwrap_or("");
    let browsers = ["chrome", "edge", "firefox", "brave", "vivaldi", "opera", "chromium"];
    !name.is_empty()
        && browsers.iter().any(|b| browser.ends_with(b))
        && parts
            .iter()
            .any(|p| *p == name || p.strip_prefix(&name).is_some_and(|rest| rest.starts_with(':')))
}

/// Up to five installed names that sound like `want`, the closest first.
pub fn close_matches<'a>(names: impl Iterator<Item = &'a str>, want: &str) -> Vec<&'a str> {
    let words = |s: &str| -> Vec<String> {
        let s = s.to_lowercase();
        (s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(String::from))
        .collect()
    };
    let want = words(want);
    let letters: usize = want.iter().map(|w| w.chars().count()).sum();
    let mut found: Vec<(usize, &str)> = names
        .filter(|n| !n.to_lowercase().contains("uninstall"))
        .filter_map(|n| {
            let has = words(n);
            let off = want
                .iter()
                .map(|w| has.iter().map(|h| distance(w, h)).min())
                .sum::<Option<usize>>()?;
            // A third of the letters may be wrong.
            (letters > 0 && off * 3 <= letters).then_some((off, n))
        })
        .collect();
    found.sort_by_key(|(off, n)| (*off, n.len()));
    found.dedup();
    found.into_iter().take(5).map(|f| f.1).collect()
}

/// How many letters to add, drop or change to get from `a` to `b`.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let change = corner + usize::from(x != *y);
            corner = row[j + 1];
            row[j + 1] = change.min(corner + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

pub(crate) fn letters(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// `typed` is not in `there`, the text before the cursor: the end of `there`.
/// Capitals do not count, as Word corrects them.
pub(crate) fn differs(there: &str, typed: &str) -> Option<String> {
    let plain = |s: &str| letters(s).to_lowercase();
    let typed: Vec<char> = plain(typed).chars().collect();
    let end: String = typed[typed.len().saturating_sub(60)..].iter().collect();
    if end.is_empty() || plain(there).contains(&end) {
        return None;
    }
    let there: Vec<char> = there.chars().collect();
    Some(there[there.len().saturating_sub(80)..].iter().collect())
}

#[cfg(windows)]
pub use win::{WinDesktop, front_app, front_display};

#[cfg(windows)]
mod win {
    use std::time::{Duration, Instant};

    use leap_core::privacy::TargetBinding;
    use leap_core::safety::EVENT_TAG;
    use leap_windows::win::{ax::document_text, capture::display_rects, probe};
    use leap_windows::winlist;
    use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, MOUSEINPUT,
        SendInput, VK_ESCAPE, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK,
    };
    use windows::Win32::UI::Shell::{
        ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE, AssocQueryStringW, BHID_EnumItems, FOLDERID_AppsFolder,
        IEnumShellItems, IShellItem, KF_FLAG_DEFAULT, SHGetKnownFolderItem, SIGDN, SIGDN_NORMALDISPLAY,
        SIGDN_PARENTRELATIVEPARSING, ShellExecuteW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GA_ROOTOWNER, GetAncestor, GetForegroundWindow, GetWindowRect, IsIconic, IsZoomed, PostMessageW, SW_MAXIMIZE,
        SW_MINIMIZE, SW_RESTORE, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos,
        ShowWindow, WM_CLOSE,
    };
    use windows::core::{HSTRING, PWSTR, w};

    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_MOVE, MOUSEEVENTF_VIRTUALDESK,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };

    /// About 5000 tokens.
    const READ_CHARS: i32 = 20_000;

    use super::{Desktop, Do, View, Win, best_match, close_matches};

    fn foreground() -> HWND {
        // SAFETY: a plain read.
        unsafe { GetForegroundWindow() }
    }

    fn mine(pid: u32) -> bool {
        pid == std::process::id()
    }

    /// The program that opens web pages.
    fn browser() -> Option<std::path::PathBuf> {
        let mut path = [0u16; 1024];
        let mut size = path.len() as u32;
        // SAFETY: the buffer and its size belong together, and both outlive the call.
        unsafe {
            AssocQueryStringW(
                ASSOCF_IS_PROTOCOL,
                ASSOCSTR_EXECUTABLE,
                w!("https"),
                w!("open"),
                Some(PWSTR(path.as_mut_ptr())),
                &mut size,
            )
        }
        .ok()
        .ok()?;
        let end = path.iter().position(|c| *c == 0)?;
        Some(String::from_utf16(&path[..end]).ok()?.into()).filter(|p: &std::path::PathBuf| p.is_file())
    }

    /// The app in front. None while that is nothing, or Leap itself.
    pub fn front_app() -> Option<TargetBinding> {
        let (pid, _) = probe::owner_of(foreground());
        let start_time = probe::start_time(pid).filter(|_| !mine(pid))?;
        Some(TargetBinding { pid, start_time })
    }

    /// The display the window in front is on, unless that is Leap's.
    pub fn front_display() -> Option<u32> {
        let h = foreground();
        (!mine(probe::pid_of(h))).then(|| bounds(h).map(display_of))?
    }

    /// `[x, y, w, h]` as it looks on screen (without the invisible border).
    fn bounds(h: HWND) -> Option<[i32; 4]> {
        let raw = probe::raw_windows().into_iter().find(|w| w.hwnd == h.0 as isize)?;
        let [l, t, r, b] = raw.bounds;
        Some([l, t, r - l, b - t])
    }

    /// The part of the screen in the screenshot, `[x, y, w, h]`.
    fn shown(view: View) -> Option<[f64; 4]> {
        view.region.or_else(|| {
            let d = *display_rects().get(view.display.checked_sub(1)? as usize)?;
            Some([d[0], d[1], d[2] - d[0], d[3] - d[1]].map(f64::from))
        })
    }

    fn display_of([x, y, w, h]: [i32; 4]) -> u32 {
        let part = |d: &[i32; 4]| {
            let across = i64::from((x + w).min(d[2]) - x.max(d[0])).max(0);
            across * i64::from((y + h).min(d[3]) - y.max(d[1])).max(0)
        };
        let all = display_rects();
        // The earlier display (the main one first) wins a tie.
        let best = (0..all.len()).rev().max_by_key(|i| part(&all[*i]));
        best.map_or(1, |i| i as u32 + 1)
    }

    /// Send input that the monitor knows is not the user's.
    fn send(inputs: &[INPUT]) {
        // SAFETY: a slice of fully initialized INPUT records.
        unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    }

    fn mouse(dx: i32, dy: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    dwFlags: flags,
                    dwExtraInfo: EVENT_TAG as usize,
                    ..Default::default()
                },
            },
        }
    }

    fn key(flags: KEYBD_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_ESCAPE,
                    dwFlags: flags,
                    dwExtraInfo: EVENT_TAG as usize,
                    ..Default::default()
                },
            },
        }
    }

    /// It is up and in front, itself or with its own dialog on top. Another
    /// window of the same app does not count: all of Chrome is one process.
    fn in_front(h: HWND) -> bool {
        let f = foreground();
        // SAFETY: plain queries.
        unsafe { !IsIconic(h).as_bool() && (f == h || GetAncestor(f, GA_ROOTOWNER) == h) }
    }

    /// Bring a window to the front. Windows allows that only to the program
    /// that got the last input, so an empty mouse event goes out first.
    fn bring(h: HWND) -> Result<(), String> {
        for i in 0..12 {
            // SAFETY: calls on a window handle; a stale one only makes them fail.
            if unsafe { IsIconic(h) }.as_bool() {
                let _ = unsafe { ShowWindow(h, SW_RESTORE) };
            }
            // Nothing can come in front of an open Start menu or Search.
            let front = app_name(probe::pid_of(foreground()));
            if ["SearchHost", "StartMenuExperienceHost", "ShellExperienceHost"].contains(&front.as_str()) {
                send(&[key(Default::default()), key(KEYEVENTF_KEYUP)]);
                std::thread::sleep(Duration::from_millis(150));
            }
            send(&[mouse(0, 0, Default::default())]);
            // SAFETY: as above.
            unsafe {
                // Parsec's own window in front refuses every request, but a
                // window that is restored (maximized or not) is activated.
                if i == 3 {
                    let _ = ShowWindow(h, SW_MINIMIZE);
                    let _ = ShowWindow(h, SW_RESTORE);
                }
                let _ = SetForegroundWindow(h);
            }
            for _ in 0..5 {
                if in_front(h) {
                    // Some app may take the front straight back.
                    std::thread::sleep(Duration::from_millis(100));
                    if in_front(h) {
                        return Ok(());
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        Err("Windows did not let that window come to the front".into())
    }

    /// Put the visible edges of a window at `[x, y, w, h]`, then say where it
    /// really is: apps have smallest sizes and may refuse.
    fn place(h: HWND, want: [i32; 4]) -> Result<[i32; 4], String> {
        // SAFETY: as in `bring`.
        unsafe {
            if IsIconic(h).as_bool() || IsZoomed(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
                std::thread::sleep(Duration::from_millis(150));
            }
            // Twice: on a display with another scale the first move resizes it.
            for _ in 0..2 {
                let mut outer = RECT::default();
                GetWindowRect(h, &mut outer).map_err(|e| e.message())?;
                let [vx, vy, vw, vh] = bounds(h).ok_or("the window is gone")?;
                let (left, top) = (vx - outer.left, vy - outer.top);
                let (wide, high) = (outer.right - outer.left - vw, outer.bottom - outer.top - vh);
                SetWindowPos(
                    h,
                    None,
                    want[0] - left,
                    want[1] - top,
                    want[2] + wide,
                    want[3] + high,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
                .map_err(|e| format!("Windows refused: {}", e.message()))?;
                std::thread::sleep(Duration::from_millis(60));
            }
        }
        bounds(h).ok_or_else(|| "the window is gone".into())
    }

    /// The display's area without the taskbar, `[x, y, w, h]`.
    fn work_area(h: HWND) -> [i32; 4] {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: a sized struct and the nearest monitor, which always exists.
        let _ = unsafe { GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut info) };
        let r = info.rcWork;
        [r.left, r.top, r.right - r.left, r.bottom - r.top]
    }

    fn text(item: &IShellItem, kind: SIGDN) -> Option<String> {
        // SAFETY: the string is ours to free, once, after copying it.
        unsafe {
            let p = item.GetDisplayName(kind).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        }
    }

    /// Everything in the Start menu's app list: (name, id).
    fn apps() -> Result<Vec<(String, String)>, String> {
        let err = |e: windows::core::Error| format!("the list of apps: {}", e.message());
        // SAFETY: COM is started for this thread first; plain shell calls.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None).map_err(err)?;
            let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems).map_err(err)?;
            let mut out = Vec::new();
            loop {
                let mut one = [None];
                if items.Next(&mut one, None).is_err() {
                    break;
                }
                let [Some(item)] = one else { break };
                if let (Some(name), Some(id)) = (
                    text(&item, SIGDN_NORMALDISPLAY),
                    text(&item, SIGDN_PARENTRELATIVEPARSING),
                ) {
                    out.push((name, id));
                }
            }
            Ok(out)
        }
    }

    fn app_name(pid: u32) -> String {
        let path = probe::image_path(pid).unwrap_or_default();
        let file = path.rsplit('\\').next().unwrap_or_default();
        file.strip_suffix(".exe").unwrap_or(file).to_string()
    }

    #[derive(Default)]
    pub struct WinDesktop {
        /// Work in this app only.
        pub only: Option<TargetBinding>,
        /// Window ids by position: W1 is the first. Kept for the whole task.
        known: Vec<isize>,
        before: Option<isize>,
    }

    impl WinDesktop {
        /// Windows a person would call open: (hwnd, pid, title), front first.
        fn list(&self) -> Vec<(isize, u32, String)> {
            let mut all: Vec<_> = probe::raw_windows()
                .into_iter()
                .filter(|w| w.visible && !w.cloaked && !w.tool && !winlist::is_shell_window(&w.class))
                .filter_map(|w| {
                    let (pid, _) = winlist::owner(&w);
                    let title = probe::title(w.hwnd);
                    let wanted = self.only.is_none_or(|t| t.pid == pid);
                    (wanted && !mine(pid) && !title.trim().is_empty()).then_some((w.hwnd, pid, title))
                })
                .collect();
            // Always-on-top windows come before the one in front otherwise.
            let front = foreground().0 as isize;
            all.sort_by_key(|w| w.0 != front);
            all
        }

        fn id(&mut self, hwnd: isize) -> String {
            let i = self.known.iter().position(|k| *k == hwnd).unwrap_or_else(|| {
                self.known.push(hwnd);
                self.known.len() - 1
            });
            format!("W{}", i + 1)
        }

        /// In a new window of the user's own browser.
        fn open_site(&mut self, name: &str, address: &str) -> Result<String, String> {
            let browser = browser().ok_or("no browser is set as the default")?;
            let before: Vec<isize> = self.list().iter().map(|w| w.0).collect();
            std::process::Command::new(browser)
                .args(["--new-window", address])
                .spawn()
                .map_err(|e| format!("could not start the browser: {e}"))?;
            let (until, mut new) = (Instant::now() + Duration::from_secs(10), None);
            while Instant::now() < until {
                std::thread::sleep(Duration::from_millis(60));
                let Some((h, _, title)) = self.list().into_iter().find(|w| !before.contains(&w.0)) else {
                    continue;
                };
                let since = *new.get_or_insert_with(Instant::now);
                // The next request may name the site, and only the title tells which window that is.
                if super::shows_site(&title, name) || since.elapsed() > Duration::from_secs(4) {
                    bring(probe::hwnd(h))?;
                    return Ok(format!("{name} is open in a new window, {} ({title:?})", self.id(h)));
                }
            }
            Err(format!("{name} was opened, but no new window has appeared"))
        }

        fn find(&self, id: &str) -> Result<HWND, String> {
            let i = id.trim_start_matches('W').parse::<usize>().ok();
            let hwnd = i.and_then(|i| self.known.get(i.checked_sub(1)?).copied());
            // Still open, and still one of the listed windows.
            hwnd.filter(|h| self.list().iter().any(|w| w.0 == *h))
                .map(probe::hwnd)
                .ok_or_else(|| format!("there is no window {id} now"))
        }
    }

    impl Desktop for WinDesktop {
        fn windows(&mut self, view: View) -> Vec<Win> {
            let shown = shown(view);
            let mut out = Vec::new();
            for (hwnd, pid, title) in self.list() {
                let h = probe::hwnd(hwnd);
                // SAFETY: a plain query.
                let hidden = unsafe { IsIconic(h) }.as_bool();
                let Some(b) = bounds(h) else { continue };
                let display = display_of(b);
                let at = shown.filter(|_| !hidden).map(|[x, y, w, h]| {
                    let b = b.map(f64::from);
                    [(b[0] - x) / w, (b[1] - y) / h, b[2] / w, b[3] / h]
                });
                out.push(Win {
                    id: self.id(hwnd),
                    app: app_name(pid),
                    title,
                    display,
                    at,
                });
            }
            out
        }

        fn open(&mut self, name: &str) -> Result<String, String> {
            if self.only.is_some() {
                return Err("this run works in one app only".into());
            }
            let apps = apps()?;
            let names = apps.iter().map(|a| a.0.as_str());
            let i = best_match(names.clone(), name);
            if i.is_none()
                && let Some(address) = super::site(name)
            {
                return self.open_site(name, address);
            }
            let i = i.ok_or_else(|| match close_matches(names, name)[..] {
                [] => format!("no installed app is called {name:?}"),
                ref close => format!("no installed app is called {name:?}; installed with a similar name: {close:?}"),
            })?;
            let (name, id) = &apps[i];
            let before: Vec<isize> = self.list().iter().map(|w| w.0).collect();
            let front_before = foreground().0 as isize;
            // SAFETY: an id from the Start menu's own list, no arguments.
            let r = unsafe {
                ShellExecuteW(
                    None,
                    w!("open"),
                    &HSTRING::from(format!("shell:AppsFolder\\{id}")),
                    None,
                    None,
                    SW_SHOWNORMAL,
                )
            };
            if r.0 as usize <= 32 {
                return Err(format!("Windows could not start {name}"));
            }
            let until = Instant::now() + Duration::from_secs(10);
            while Instant::now() < until {
                std::thread::sleep(Duration::from_millis(60));
                let now = self.list();
                if let Some((h, _, title)) = now.iter().find(|w| !before.contains(&w.0)) {
                    let (h, title) = (*h, title.clone());
                    bring(probe::hwnd(h))?;
                    return Ok(format!("{name} is open as {} ({title:?})", self.id(h)));
                }
                // An app that was already running comes forward instead.
                let f = foreground().0 as isize;
                if f != front_before && now.iter().any(|w| w.0 == f) {
                    return Ok(format!("{name} came to the front as {}", self.id(f)));
                }
            }
            Err(format!("{name} was started, but no window has appeared"))
        }

        fn window(&mut self, id: &str, what: &Do, view: View) -> Result<String, String> {
            let h = self.find(id)?;
            let displays = display_rects();
            let rect = |n: u32| {
                let d = displays.get(n.checked_sub(1)? as usize)?;
                Some([d[0], d[1], d[2] - d[0], d[3] - d[1]])
            };
            let now = bounds(h).ok_or("the window is gone")?;
            let seen = shown(view).ok_or("no such display")?;
            let part = |from: f64, f: f64, of: f64| (from + f * of).round() as i32;
            let scaled = |f: f64, by: i32| (f * f64::from(by)).round() as i32;
            let show = |cmd, name: &str| {
                // SAFETY: as in `bring`.
                let _ = unsafe { ShowWindow(h, cmd) };
                std::thread::sleep(Duration::from_millis(200));
                Ok(format!("{id} is {name}"))
            };
            let want = match what {
                Do::Front => return bring(h).map(|()| format!("{id} is in front")),
                Do::Maximize => return show(SW_MAXIMIZE, "maximized").and_then(|s| bring(h).map(|()| s)),
                Do::Minimize => return show(SW_MINIMIZE, "minimized"),
                Do::Restore => return show(SW_RESTORE, "restored").and_then(|s| bring(h).map(|()| s)),
                Do::Close => {
                    // SAFETY: asks the app to close; it may ask to save first.
                    unsafe { PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)) }.map_err(|e| e.message())?;
                    std::thread::sleep(Duration::from_millis(400));
                    return Ok(if self.find(id).is_ok() {
                        format!("{id} was asked to close and is still open")
                    } else {
                        format!("{id} is closed")
                    });
                }
                Do::Fill([x, y, w, hh]) => {
                    let a = work_area(h);
                    [
                        a[0] + scaled(*x, a[2]),
                        a[1] + scaled(*y, a[3]),
                        scaled(*w, a[2]),
                        scaled(*hh, a[3]),
                    ]
                }
                Do::Move(x, y) => [part(seen[0], *x, seen[2]), part(seen[1], *y, seen[3]), now[2], now[3]],
                Do::Size(w, hh) => [now[0], now[1], part(0.0, *w, seen[2]), part(0.0, *hh, seen[3])],
                Do::Display(n) => {
                    let to = rect(*n).ok_or_else(|| format!("there are {} displays", displays.len()))?;
                    let from = rect(display_of(now)).ok_or("no such display")?;
                    // The same place there, and no larger than the display.
                    let (w, hh) = (now[2].min(to[2]), now[3].min(to[3]));
                    let x = (now[0] - from[0]).clamp(0, to[2] - w);
                    let y = (now[1] - from[1]).clamp(0, to[3] - hh);
                    [to[0] + x, to[1] + y, w, hh]
                }
            };
            // SAFETY: a plain query.
            let was_full = unsafe { IsZoomed(h) }.as_bool();
            let got = place(h, want)?;
            if was_full && matches!(what, Do::Display(_)) {
                return show(SW_MAXIMIZE, "maximized on the other display");
            }
            bring(h)?;
            let off = |i: usize| (got[i] - want[i]).abs() > 12;
            if off(0) || off(1) {
                return Err(format!("{id} did not move to where it was sent"));
            }
            Ok(if off(2) || off(3) {
                format!("{id} moved, but the app keeps its own size")
            } else {
                format!("{id} is there now, on display {}", display_of(got))
            })
        }

        fn media(&mut self, key: &str) -> Result<(), String> {
            crate::paste::press(&[match key {
                "play" => VK_MEDIA_PLAY_PAUSE,
                "next" => VK_MEDIA_NEXT_TRACK,
                "previous" => VK_MEDIA_PREV_TRACK,
                _ => return Err("media is play, next or previous".into()),
            }]);
            Ok(())
        }

        fn read(&mut self) -> Result<String, String> {
            let front = foreground().0 as isize;
            if !self.list().iter().any(|w| w.0 == front) {
                return Err("no window to read is in front".into());
            }
            document_text(front, READ_CHARS)
        }

        fn paste(&mut self, text: &str) -> Result<bool, String> {
            let front = foreground().0 as isize;
            match self.list().iter().find(|w| w.0 == front) {
                Some((_, pid, _)) => crate::paste::paste(front, &app_name(*pid), text),
                None => Ok(false),
            }
        }

        fn arrived(&self, typed: &str) -> Result<(), String> {
            crate::paste::arrived(self.front().ok_or("")?, typed)
        }

        fn is_leap(&self, view: View, x: f64, y: f64) -> bool {
            let Some([left, top, w, h]) = shown(view) else {
                return false;
            };
            let (px, py) = ((left + x * w) as i32, (top + y * h) as i32);
            // Leap stays on top, so nothing can cover it.
            probe::raw_windows().iter().any(|w| {
                let [l, t, r, b] = w.bounds;
                mine(w.pid) && w.on_screen() && px >= l && px < r && py >= t && py < b
            })
        }

        fn point(&mut self, view: View, x: f64, y: f64) {
            let Some([left, top, w, h]) = shown(view) else { return };
            let mut from = POINT::default();
            // SAFETY: plain queries into our own variable.
            let [vx, vy, vw, vh] = unsafe {
                let _ = GetCursorPos(&mut from);
                [
                    SM_XVIRTUALSCREEN,
                    SM_YVIRTUALSCREEN,
                    SM_CXVIRTUALSCREEN,
                    SM_CYVIRTUALSCREEN,
                ]
                .map(|m| f64::from(GetSystemMetrics(m)))
            };
            let (fx, fy) = (f64::from(from.x), f64::from(from.y));
            let (tx, ty) = (left + x * w, top + y * h);
            const STEPS: u32 = 24;
            for i in 1..=STEPS {
                let t = f64::from(i) / f64::from(STEPS);
                let t = t * t * (3.0 - 2.0 * t); // starts and ends gently
                let on = |at: f64, from: f64, size: f64| ((at - from) * 65535.0 / (size - 1.0).max(1.0)).round() as i32;
                let flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
                send(&[mouse(
                    on(fx + (tx - fx) * t, vx, vw),
                    on(fy + (ty - fy) * t, vy, vh),
                    flags,
                )]);
                std::thread::sleep(Duration::from_millis(12));
            }
        }

        fn pointer(&self, view: View) -> Option<(f64, f64)> {
            let area = shown(view)?;
            let mut at = POINT::default();
            // SAFETY: a plain query into our own variable.
            unsafe { GetCursorPos(&mut at) }.ok()?;
            super::within(area, at.x, at.y)
        }

        fn front(&self) -> Option<isize> {
            let h = foreground();
            (!h.is_invalid() && !mine(probe::pid_of(h))).then_some(h.0 as isize)
        }

        fn remember_front(&mut self) {
            let h = foreground();
            if !mine(probe::pid_of(h)) {
                self.before = Some(h.0 as isize);
            }
        }

        fn refocus(&mut self) -> Result<(), String> {
            let open = self.list();
            let f = foreground().0 as isize;
            let back = self.before.take().filter(|b| open.iter().any(|w| w.0 == *b));
            // Nothing remembered: only Leap itself has to step back.
            let in_front = open.iter().any(|w| w.0 == f);
            if back.is_none() && (in_front || (self.only.is_none() && !mine(probe::pid_of(foreground())))) {
                return Ok(());
            }
            // SAFETY: a plain query.
            let up = |w: &&(isize, u32, String)| !unsafe { IsIconic(probe::hwnd(w.0)) }.as_bool();
            match back.or_else(|| open.iter().find(up).map(|w| w.0)) {
                Some(h) => bring(probe::hwnd(h)),
                None if self.only.is_some() => Err("the app has no window to work in".into()),
                None => Ok(()), // only the desktop
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sites_are_known_by_name() {
        assert_eq!(site("LinkedIn"), Some("https://www.linkedin.com/"));
        assert_eq!(site("linked"), None);
        for (title, name) in [
            ("(3) Feed | LinkedIn - Google Chrome", "linkedin"),
            ("LinkedIn: Log In or Sign Up - Google Chrome", "LinkedIn"),
            ("Inbox (49,182) - ann@example.com - Gmail - Google Chrome", "gmail"),
            ("Gmail \u{2014} Mozilla Firefox", "gmail"),
        ] {
            assert!(shows_site(title, name), "{title}");
        }
        for (title, name) in [
            ("LinkedIn tips - Google Chrome", "linkedin"),
            ("Gmail - Notepad", "gmail"),
            ("New Tab - Google Chrome", "google chrome"),
            ("New Tab - Google Chrome", ""),
        ] {
            assert!(!shows_site(title, name), "{title}");
        }
    }

    /// Opens two windows of the user's browser.
    #[test]
    #[cfg(windows)]
    #[ignore = "opens windows: cargo test --release -p plexar-leap --lib two_sites -- --ignored --nocapture"]
    fn two_sites_stand_side_by_side() {
        let mut d = WinDesktop::default();
        let view = View {
            display: 1,
            region: None,
        };
        let mut at = Vec::new();
        for (name, side) in [("wikipedia", 0.0), ("github", 0.5)] {
            let begun = std::time::Instant::now();
            println!("{:?} in {:?}", d.open(name), begun.elapsed());
            let w = d
                .windows(view)
                .into_iter()
                .find(|w| shows_site(&w.title, name))
                .unwrap();
            println!("{:?}", d.window(&w.id, &Do::Fill([side, 0.0, 0.5, 1.0]), view));
            at.push(w.id);
        }
        assert_ne!(at[0], at[1]);
        for id in at {
            d.window(&id, &Do::Close, view).unwrap();
        }
    }

    #[test]
    fn typed_text_is_compared_with_what_stands_there() {
        assert_eq!(differs("Dear Ann,\r\nthank you", "dear Ann,\nthank you"), None);
        assert_eq!(
            differs("Dear Ann, thnk you", "thank you").as_deref(),
            Some("Dear Ann, thnk you")
        );
        let long = "word ".repeat(100);
        assert_eq!(differs(&long[300..], &long), None);
        assert_eq!(differs("", "text").as_deref(), Some(""));
        assert_eq!(differs("a", " - "), None);
    }

    #[test]
    fn window_lines_are_read_in_screenshot_pixels() {
        let p = |l: &str| parse_window(l, [1000.0, 500.0]);
        assert_eq!(p("window W2 left"), Ok(("W2".into(), Do::Fill([0.0, 0.0, 0.5, 1.0]))));
        assert_eq!(p("window w2 move 100 250"), Ok(("W2".into(), Do::Move(0.1, 0.5))));
        assert_eq!(p("window W1 size 500 250"), Ok(("W1".into(), Do::Size(0.5, 0.5))));
        assert_eq!(p("window W1 display 3"), Ok(("W1".into(), Do::Display(3))));
        for bad in [
            "window",
            "window W1",
            "window W1 explode",
            "window W1 move 5",
            "window W1 move a b",
            "window W1 size 0 5",
            "window W1 display 0",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn open_finds_the_app_a_person_means() {
        let apps = [
            "Uninstall Notes",
            "Notepad++",
            "Notepad",
            "Google Chrome",
            "Microsoft Edge",
        ];
        let m = |w: &str| best_match(apps.iter().copied(), w).map(|i| apps[i]);
        assert_eq!(m("notepad"), Some("Notepad"));
        assert_eq!(m("Notepad.exe"), Some("Notepad"));
        assert_eq!(m("chrome"), Some("Google Chrome"));
        assert_eq!(m("notes"), None, "never an uninstaller");
        assert_eq!(m("photoshop"), None);
        let close = |w: &str| close_matches(apps.iter().copied(), w);
        assert_eq!(close("Google Crome"), ["Google Chrome"]);
        assert_eq!(close("notpad"), ["Notepad", "Notepad++"]);
        assert!(close("photoshop").is_empty() && close("").is_empty());
        assert_eq!(
            close_matches(["Plexar-Studio", "Studio One"].into_iter(), "Plexer Studio"),
            ["Plexar-Studio"]
        );
        assert_eq!(parse_open("open \"Paint\""), Some("Paint"));
        assert_eq!(parse_open("open \"\""), None);
    }
}
