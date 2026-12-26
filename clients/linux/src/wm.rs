//! Asking the X11 window manager about windows and to move, size, raise or
//! close them (EWMH), for an agent that works on the whole desktop.

use std::time::Duration;

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, MOTION_NOTIFY_EVENT, Window,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::wrapper::ConnectionExt as _;

use crate::x11::{X11, e, key};

/// A window a person would call open.
#[derive(Debug, Clone)]
pub struct Open {
    pub id: Window,
    pub pid: u32,
    pub app: String,
    pub title: String,
    /// `[x, y, w, h]` with the title bar, without a shadow the app draws itself.
    pub rect: [i32; 4],
    /// Minimized, or on another workspace.
    pub hidden: bool,
    /// Every name the app goes by, for the password manager rule.
    pub names: Vec<String>,
}

impl X11 {
    fn atom(&self, name: &str) -> u32 {
        (self.conn.intern_atom(false, name.as_bytes()).ok())
            .and_then(|c| c.reply().ok())
            .map_or(0, |r| r.atom)
    }

    fn list_of(&self, w: Window, prop: &str, kind: AtomEnum) -> Vec<u32> {
        self.prop32(w, self.atom(prop), kind, 4096)
    }

    /// The window that gets the keys.
    pub fn active(&self) -> Option<Window> {
        (self.list_of(self.root, "_NET_ACTIVE_WINDOW", AtomEnum::WINDOW).first())
            .copied()
            .filter(|w| *w != x11rb::NONE)
    }

    pub fn pid_of(&self, w: Window) -> Option<u32> {
        self.list_of(w, "_NET_WM_PID", AtomEnum::CARDINAL).first().copied()
    }

    /// Left, right, top and bottom: what the title bar and borders add around
    /// the app's own window, less the shadow the app draws inside it.
    fn edges(&self, w: Window) -> [i32; 4] {
        let four = |prop| {
            let v = self.list_of(w, prop, AtomEnum::CARDINAL);
            [0, 1, 2, 3].map(|i| v.get(i).copied().unwrap_or(0) as i32)
        };
        let (frame, shadow) = (four("_NET_FRAME_EXTENTS"), four("_GTK_FRAME_EXTENTS"));
        [0, 1, 2, 3].map(|i| frame[i] - shadow[i])
    }

    /// Open windows, the front one first.
    pub fn open_windows(&self) -> Vec<Open> {
        let skip = ["_NET_WM_WINDOW_TYPE_DOCK", "_NET_WM_WINDOW_TYPE_DESKTOP"].map(|a| self.atom(a));
        let no_taskbar = self.atom("_NET_WM_STATE_SKIP_TASKBAR");
        let active = self.active();
        let mut all: Vec<Open> = (self
            .list_of(self.root, "_NET_CLIENT_LIST_STACKING", AtomEnum::WINDOW)
            .into_iter())
        .rev()
        .filter(|w| {
            let kinds = self.list_of(*w, "_NET_WM_WINDOW_TYPE", AtomEnum::ATOM);
            let state = self.list_of(*w, "_NET_WM_STATE", AtomEnum::ATOM);
            !kinds.iter().any(|k| skip.contains(k)) && !state.contains(&no_taskbar)
        })
        .filter_map(|id| {
            let w = self.describe(id)?;
            let title = self.full_title(id);
            let names = self.app_names(&w);
            let [left, right, top, bottom] = self.edges(id);
            let [x, y, wide, high] = w.rect;
            (!title.trim().is_empty()).then_some(Open {
                id,
                pid: w.pid?,
                // The window class: programs such as python3 run many apps.
                app: names.last().cloned().unwrap_or_default(),
                title,
                rect: [x - left, y - top, wide + left + right, high + top + bottom],
                hidden: w.hidden || !w.viewable,
                names,
            })
        })
        .collect();
        all.sort_by_key(|w| Some(w.id) != active);
        all
    }

    fn full_title(&self, w: Window) -> String {
        let utf8 = (self.conn)
            .get_property(false, w, self.atom("_NET_WM_NAME"), AtomEnum::ANY, 0, 1024)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| String::from_utf8_lossy(&r.value).into_owned());
        utf8.filter(|t| !t.is_empty()).unwrap_or_else(|| self.title(w))
    }

    fn ask(&self, w: Window, what: &str, data: [u32; 5]) -> Result<(), String> {
        let event = ClientMessageEvent::new(32, w, self.atom(what), data);
        let to = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        self.conn
            .send_event(false, self.root, to, event)
            .map_err(e)?
            .check()
            .map_err(e)
    }

    /// Bring a window to the front, also a minimized one.
    pub fn activate(&self, w: Window) -> Result<(), String> {
        for _ in 0..10 {
            // 2: asked by a tool the user runs, which window managers obey.
            self.ask(w, "_NET_ACTIVE_WINDOW", [2, 0, 0, 0, 0])?;
            for _ in 0..10 {
                std::thread::sleep(Duration::from_millis(20));
                if self.active() == Some(w) {
                    return Ok(());
                }
            }
        }
        Err("the desktop did not let that window come to the front".into())
    }

    /// Asks the app to close; it may ask to save first.
    pub fn close(&self, w: Window) -> Result<(), String> {
        self.ask(w, "_NET_CLOSE_WINDOW", [0, 2, 0, 0, 0])
    }

    pub fn minimize(&self, w: Window) -> Result<(), String> {
        const ICONIC: u32 = 3;
        self.ask(w, "WM_CHANGE_STATE", [ICONIC, 0, 0, 0, 0])
    }

    pub fn maximize(&self, w: Window, on: bool) -> Result<(), String> {
        let [across, down] = self.maximized();
        self.ask(w, "_NET_WM_STATE", [on.into(), across, down, 2, 0])
    }

    fn maximized(&self) -> [u32; 2] {
        ["_NET_WM_STATE_MAXIMIZED_HORZ", "_NET_WM_STATE_MAXIMIZED_VERT"].map(|a| self.atom(a))
    }

    pub fn is_maximized(&self, w: Window) -> bool {
        let state = self.list_of(w, "_NET_WM_STATE", AtomEnum::ATOM);
        self.maximized().iter().all(|a| state.contains(a))
    }

    /// Put the visible edges of a window at `[x, y, w, h]`. Apps have smallest
    /// sizes and may refuse: read `open_windows` for where it really is.
    pub fn place(&self, w: Window, want: [i32; 4]) -> Result<(), String> {
        let state = self.list_of(w, "_NET_WM_STATE", AtomEnum::ATOM);
        if self.maximized().iter().any(|a| state.contains(a)) {
            self.maximize(w, false)?;
            std::thread::sleep(Duration::from_millis(150));
        }
        let [left, right, top, bottom] = self.edges(w);
        // Static gravity: x and y are those of the app's own window.
        const STATIC: u32 = 10;
        let flags = STATIC | 0b1111 << 8 | 2 << 12;
        let size = |v: i32| v.max(1) as u32;
        self.ask(
            w,
            "_NET_MOVERESIZE_WINDOW",
            [
                flags,
                (want[0] + left) as u32,
                (want[1] + top) as u32,
                size(want[2] - left - right),
                size(want[3] - top - bottom),
            ],
        )?;
        std::thread::sleep(Duration::from_millis(150));
        Ok(())
    }

    /// The part of `display` (`[x, y, w, h]`) that panels leave free.
    pub fn work_area(&self, display: [i32; 4]) -> [i32; 4] {
        let desktop = self.list_of(self.root, "_NET_CURRENT_DESKTOP", AtomEnum::CARDINAL);
        let desktop = desktop.first().copied().unwrap_or(0) as usize;
        let all = self.list_of(self.root, "_NET_WORKAREA", AtomEnum::CARDINAL);
        let Some(&[x, y, w, h]) = all.chunks_exact(4).nth(desktop) else {
            return display;
        };
        let free = [x, y, w, h].map(|v| v as i32);
        let (l, t) = (free[0].max(display[0]), free[1].max(display[1]));
        let r = (free[0] + free[2]).min(display[0] + display[2]);
        let b = (free[1] + free[3]).min(display[1] + display[3]);
        if r > l && b > t { [l, t, r - l, b - t] } else { display }
    }

    pub fn move_pointer(&self, x: i32, y: i32) -> Result<(), String> {
        (self.conn)
            .xtest_fake_input(MOTION_NOTIFY_EVENT, 0, 0, self.root, x as i16, y as i16, 0)
            .map_err(e)?;
        self.conn.flush().map_err(e)
    }

    /// The right Ctrl key is held, whatever app is in front; and a key other
    /// than Ctrl is.
    pub fn talk_keys(&self) -> Result<(bool, bool), String> {
        let down = self.conn.query_keymap().map_err(e)?.reply().map_err(e)?.keys;
        let is = |code: u8| down[usize::from(code / 8)] & (1 << (code % 8)) != 0;
        let codes = |sym| -> Result<Vec<u8>, String> { Ok(self.keycodes_for(sym)?.into_iter().map(|c| c.0).collect()) };
        let (left, right) = (codes(0xffe3)?, codes(0xffe4)?);
        let other = (8..=255).any(|c| is(c) && !left.contains(&c) && !right.contains(&c));
        Ok((right.into_iter().any(is), other))
    }

    /// Press and let go of one key, by its X keysym.
    pub fn tap(&self, keysym: u32) -> Result<(), String> {
        key(self, keysym, true)?;
        key(self, keysym, false)?;
        self.conn.sync().map_err(e)
    }
}
