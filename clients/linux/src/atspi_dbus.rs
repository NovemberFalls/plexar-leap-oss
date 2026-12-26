//! The AT-SPI bus over zbus (Linux only): the registry's applications, the
//! pid behind each connection, and per-object Accessible, Component, Text,
//! Action and EditableText calls. The walk rules live in `atspi`.
//!
//! Never run on real Linux by its author: cross-checked from macOS; the Xvfb
//! end-to-end test exercises it against at-spi2-core and a GTK app.

use std::time::{Duration, Instant};

use leap_core::backend::NOT_TAKEN;
use serde::Serialize;
use serde::de::DeserializeOwned;
use zbus::blocking::Connection;
use zbus::zvariant::{DynamicType, OwnedObjectPath, OwnedValue, Type, Value};

use crate::atspi::{NodeInfo, ObjRef, Source, has_state, press_action_index, state};

const REGISTRY: &str = "org.a11y.atspi.Registry";
const ROOT: &str = "/org/a11y/atspi/accessible/root";
const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const COMPONENT: &str = "org.a11y.atspi.Component";
const TEXT: &str = "org.a11y.atspi.Text";
const EDITABLE: &str = "org.a11y.atspi.EditableText";
const ACTION: &str = "org.a11y.atspi.Action";
/// ATSPI_COORD_TYPE_SCREEN.
const COORD_SCREEN: u32 = 0;
/// A busy application must not stall the client.
const CALL_TIMEOUT: Duration = Duration::from_millis(1500);
/// The most time to look for the cursor; a document may take five times this.
const WALK_TIME: Duration = Duration::from_secs(1);
/// A page tells of a new focus or text a little later.
const FOCUS_TIME: Duration = Duration::from_millis(800);
const TAKE_TIME: Duration = Duration::from_millis(250);
const MAX_DEPTH: usize = 64;
/// Stands in a text where a child object does.
const CHILD: char = '\u{fffc}';

fn e<E: std::fmt::Display>(err: E) -> String {
    format!("at-spi: {err}")
}

fn within(time: Duration, mut ok: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + time;
    loop {
        if ok() {
            return true;
        }
        if Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub struct DbusSource {
    conn: Connection,
}

impl DbusSource {
    /// Connect to the accessibility bus (its address comes from the session
    /// bus), turning toolkit accessibility on for apps that wait for it.
    /// Called for Private mode (an element table of the bound target) and for
    /// a caller that follows the app in front; other full-screen sessions
    /// never connect, so they never switch it on.
    pub fn connect() -> Result<DbusSource, String> {
        let session = Connection::session().map_err(e)?;
        // org.a11y.Status.IsEnabled = true: GTK4 and Qt only expose their
        // trees once an assistive technology is announced. Best effort.
        let _ = session.call_method(
            Some("org.a11y.Bus"),
            "/org/a11y/bus",
            Some("org.freedesktop.DBus.Properties"),
            "Set",
            &("org.a11y.Status", "IsEnabled", Value::from(true)),
        );
        let address: String = session
            .call_method(
                Some("org.a11y.Bus"),
                "/org/a11y/bus",
                Some("org.a11y.Bus"),
                "GetAddress",
                &(),
            )
            .map_err(e)?
            .body()
            .deserialize()
            .map_err(e)?;
        let conn = zbus::blocking::connection::Builder::address(address.as_str())
            .map_err(e)?
            .method_timeout(CALL_TIMEOUT)
            .build()
            .map_err(e)?;
        Ok(DbusSource { conn })
    }

    fn call<B, R>(&self, dest: &str, path: &str, iface: &str, method: &str, body: &B) -> Result<R, String>
    where
        B: Serialize + DynamicType,
        R: DeserializeOwned + Type,
    {
        self.conn
            .call_method(Some(dest), path, Some(iface), method, body)
            .map_err(e)?
            .body()
            .deserialize::<R>()
            .map_err(e)
    }

    fn prop<T>(&self, dest: &str, path: &str, iface: &str, name: &str) -> Result<T, String>
    where
        T: TryFrom<OwnedValue>,
        T::Error: std::fmt::Display,
    {
        let v: OwnedValue = self.call(dest, path, "org.freedesktop.DBus.Properties", "Get", &(iface, name))?;
        T::try_from(v).map_err(e)
    }

    /// Application names for `--private`, with each application's pid.
    pub fn app_names(&mut self) -> Vec<(u32, String)> {
        let mut out = Vec::new();
        for app in self.apps().unwrap_or_default() {
            if let (Some(pid), Some(name)) = (
                self.pid(&app.bus),
                self.prop::<String>(&app.bus, &app.path, ACCESSIBLE, "Name").ok(),
            ) {
                out.push((pid, name));
            }
        }
        out
    }

    fn roots(&mut self, pid: u32) -> Vec<ObjRef> {
        let apps = self.apps().unwrap_or_default();
        apps.into_iter().filter(|a| self.pid(&a.bus) == Some(pid)).collect()
    }

    fn states(&self, o: &ObjRef) -> Vec<u32> {
        self.call(&o.bus, &o.path, ACCESSIBLE, "GetState", &())
            .unwrap_or_default()
    }

    /// The text before the cursor in the field the keys go to, at most `max`
    /// characters. None: no such field, a password, or it cannot be told.
    pub fn text_before_caret(&mut self, pid: u32, max: i32) -> Option<String> {
        let until = Instant::now() + WALK_TIME;
        let o = self.roots(pid).iter().find_map(|r| self.focused(r, 0, until))?;
        if self.info(&o).ok()?.secure() {
            return None;
        }
        let caret: i32 = self.prop(&o.bus, &o.path, TEXT, "CaretOffset").ok()?;
        (caret >= 0).then_some(())?;
        self.call(&o.bus, &o.path, TEXT, "GetText", &((caret - max).max(0), caret))
            .ok()
    }

    /// The innermost object with the focus.
    fn focused(&mut self, o: &ObjRef, depth: usize, until: Instant) -> Option<ObjRef> {
        let states = self.states(o);
        if depth > MAX_DEPTH || Instant::now() > until || (depth > 0 && !has_state(&states, state::SHOWING)) {
            return None;
        }
        let kids = self.children(o).unwrap_or_default();
        (kids.iter().filter(|k| k.bus == o.bus))
            .find_map(|k| self.focused(k, depth + 1, until))
            .or_else(|| has_state(&states, state::FOCUSED).then(|| o.clone()))
    }

    /// All the text of the page or document in the window of `pid` that is
    /// active or, as Chromium does not say so, has this title; also what is scrolled out of sight, up to `max` characters.
    pub fn document_text(&mut self, pid: u32, title: &str, max: usize) -> Result<String, String> {
        let until = Instant::now() + 5 * WALK_TIME;
        let mut best = (false, String::new());
        for root in self.roots(pid) {
            for window in self.children(&root).unwrap_or_default() {
                let name = self.prop::<String>(&window.bus, &window.path, ACCESSIBLE, "Name");
                if name.is_ok_and(|n| n == title) || has_state(&self.states(&window), state::ACTIVE) {
                    self.longest(&window, 0, max, until, &mut best);
                }
            }
        }
        let best = best.1;
        if best.trim().is_empty() {
            return Err("this app does not give its text to other programs".into());
        }
        Ok(best)
    }

    /// The longest document or text field under `o`: a page can hold small
    /// ones, such as an advertisement. A web page (true) comes before all
    /// others: Firefox calls its own toolbars a document too.
    fn longest(&mut self, o: &ObjRef, depth: usize, max: usize, until: Instant, best: &mut (bool, String)) {
        let Ok(info) = self.info(o) else { return };
        if depth > MAX_DEPTH || Instant::now() > until || info.secure() || !has_state(&info.states, state::SHOWING) {
            return;
        }
        let web = info.role_name == "document web";
        if web || info.role_name.starts_with("document") || info.has("EditableText") {
            let mut text = String::new();
            self.gather(o, 0, max, until, &mut text);
            if (web, text.len()) > (best.0, best.1.len()) {
                *best = (web, text);
            }
            if web {
                return;
            }
        }
        for kid in self.children(o).unwrap_or_default() {
            if kid.bus == o.bus {
                self.longest(&kid, depth + 1, max, until, best);
            }
        }
    }

    /// The text of `o`, with that of its children where they stand in it.
    fn gather(&mut self, o: &ObjRef, depth: usize, max: usize, until: Instant, out: &mut String) {
        let (b, p) = (o.bus.as_str(), o.path.as_str());
        let (Ok(role), Ok(role_name)) = (
            self.call(b, p, ACCESSIBLE, "GetRole", &()),
            self.call(b, p, ACCESSIBLE, "GetRoleName", &()),
        ) else {
            return;
        };
        let info = NodeInfo {
            role,
            role_name,
            ..Default::default()
        };
        if depth > MAX_DEPTH || Instant::now() > until || out.len() >= max || info.secure() {
            return;
        }
        let text = self.text(o, -1).unwrap_or_default();
        let mut kids = if text.is_empty() || text.contains(CHILD) {
            self.children(o).unwrap_or_default()
        } else {
            Vec::new()
        };
        if text.is_empty() && kids.is_empty() {
            out.push_str(&self.prop::<String>(b, p, ACCESSIBLE, "Name").unwrap_or_default());
        }
        // Chromium lists the words of `text` again, as children.
        kids.retain(|k| {
            let role = || self.call::<_, String>(&k.bus, &k.path, ACCESSIBLE, "GetRoleName", &());
            k.bus == o.bus && (text.is_empty() || role().is_ok_and(|r| r != "static"))
        });
        let mut kids = kids.into_iter();
        for (i, part) in text.split(CHILD).enumerate() {
            if i > 0
                && let Some(kid) = kids.next()
            {
                self.gather(&kid, depth + 1, max, until, out);
            }
            out.extend(part.chars().take(max.saturating_sub(out.len())));
        }
        for kid in kids {
            self.gather(&kid, depth + 1, max, until, out);
        }
        if !out.ends_with('\n') && !matches!(info.role_name.as_str(), "link" | "static" | "text" | "label") {
            out.push('\n');
        }
    }
}

impl Source for DbusSource {
    fn apps(&mut self) -> Result<Vec<ObjRef>, String> {
        let kids: Vec<(String, OwnedObjectPath)> = self.call(REGISTRY, ROOT, ACCESSIBLE, "GetChildren", &())?;
        Ok(kids
            .into_iter()
            .map(|(bus, path)| ObjRef {
                bus,
                path: path.as_str().to_string(),
            })
            .collect())
    }

    fn pid(&mut self, bus: &str) -> Option<u32> {
        self.call(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "GetConnectionUnixProcessID",
            &(bus,),
        )
        .ok()
    }

    fn info(&mut self, o: &ObjRef) -> Result<NodeInfo, String> {
        let (b, p) = (o.bus.as_str(), o.path.as_str());
        let states: Vec<u32> = self.call(b, p, ACCESSIBLE, "GetState", &())?;
        // Nobody uses more of what is not shown, and a long page has much of it.
        if p != ROOT && !has_state(&states, state::SHOWING) {
            return Ok(NodeInfo {
                states,
                ..Default::default()
            });
        }
        let interfaces: Vec<String> = self.call(b, p, ACCESSIBLE, "GetInterfaces", &())?;
        let extents = if interfaces.iter().any(|i| i == COMPONENT) {
            self.call::<_, (i32, i32, i32, i32)>(b, p, COMPONENT, "GetExtents", &(COORD_SCREEN,))
                .ok()
                .map(|(x, y, w, h)| [x, y, w, h])
        } else {
            None
        };
        Ok(NodeInfo {
            role: self.call(b, p, ACCESSIBLE, "GetRole", &())?,
            role_name: self.call(b, p, ACCESSIBLE, "GetRoleName", &())?,
            name: self.prop(b, p, ACCESSIBLE, "Name").unwrap_or_default(),
            description: self.prop(b, p, ACCESSIBLE, "Description").unwrap_or_default(),
            states,
            interfaces,
            extents,
        })
    }

    fn children(&mut self, o: &ObjRef) -> Result<Vec<ObjRef>, String> {
        let kids: Vec<(String, OwnedObjectPath)> = self.call(&o.bus, &o.path, ACCESSIBLE, "GetChildren", &())?;
        Ok(kids
            .into_iter()
            .map(|(bus, path)| ObjRef {
                bus,
                path: path.as_str().to_string(),
            })
            .collect())
    }

    fn text(&mut self, o: &ObjRef, max: i32) -> Option<String> {
        let get = |end: i32| {
            self.call::<_, String>(&o.bus, &o.path, TEXT, "GetText", &(0i32, end))
                .ok()
        };
        // Firefox refuses an end past the last character.
        get(max).or_else(|| Some(get(-1)?.chars().take(max.max(0) as usize).collect()))
    }

    fn do_action(&mut self, o: &ObjRef, preferred: &[&str]) -> Result<(), String> {
        let actions: Vec<(String, String, String)> = self.call(&o.bus, &o.path, ACTION, "GetActions", &())?;
        if actions.is_empty() {
            return Err("bad_command: the element has no action".into());
        }
        // GetActions lists the names in the desktop's language; GetName(i)
        // is the untranslated one that `preferred` holds (#1142).
        let localized: Vec<String> = actions.iter().map(|a| a.0.clone()).collect();
        let untranslated = |i: i32| -> Option<String> { self.call(&o.bus, &o.path, ACTION, "GetName", &(i,)).ok() };
        // Only a known press-like action: the first action of an unknown
        // element could do anything (delete, expand, open a menu).
        let index = press_action_index(actions.len(), &localized, untranslated, preferred)
            .ok_or("bad_command: the element has no press action (click, press, activate, toggle, jump or open)")?;
        let ok: bool = self.call(&o.bus, &o.path, ACTION, "DoAction", &(index,))?;
        if ok {
            Ok(())
        } else {
            Err("bad_command: the action was refused".into())
        }
    }

    fn grab_focus(&mut self, o: &ObjRef) -> Result<(), String> {
        let ok: bool = self.call(&o.bus, &o.path, COMPONENT, "GrabFocus", &())?;
        // Keys may follow: they must not go to another field.
        if ok && within(FOCUS_TIME, || has_state(&self.states(o), state::FOCUSED)) {
            Ok(())
        } else {
            Err("bad_command: focus was refused".into())
        }
    }

    fn insert_text(&mut self, o: &ObjRef, text: &str) -> Result<(), String> {
        let count = || self.prop::<i32>(&o.bus, &o.path, TEXT, "CharacterCount").unwrap_or(0);
        let before = count();
        let caret: i32 = self.prop(&o.bus, &o.path, TEXT, "CaretOffset").unwrap_or(-1);
        let position = if caret >= 0 { caret } else { before };
        let length = text.chars().count() as i32;
        let ok = self.call(&o.bus, &o.path, EDITABLE, "InsertText", &(position, text, length));
        // Firefox says yes for a field in a page and does nothing.
        if ok == Ok(true) && within(TAKE_TIME, || count() != before) {
            Ok(())
        } else {
            Err(NOT_TAKEN.into())
        }
    }
}
