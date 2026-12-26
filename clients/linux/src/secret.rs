//! Keys in the desktop's own store (GNOME Keyring, KWallet), over the Secret
//! Service on the session bus. The desktop keeps them encrypted for this user.

use std::collections::HashMap;

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const BUS: &str = "org.freedesktop.secrets";
const ROOT: &str = "/org/freedesktop/secrets";
/// The user's standard store.
const STORE: &str = "/org/freedesktop/secrets/aliases/default";
const APP: &str = "Plexar Leap";

/// session, parameters, value, content type
type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

fn e(err: impl std::fmt::Display) -> String {
    format!("the desktop's key store: {err}")
}

struct Store {
    conn: Connection,
    session: OwnedObjectPath,
}

impl Store {
    fn open() -> Result<Store, String> {
        let conn = Connection::session().map_err(e)?;
        let service = proxy(&conn, ROOT, "Service")?;
        // "plain": the value goes over this user's own session bus only.
        let (_, session): (OwnedValue, OwnedObjectPath) =
            service.call("OpenSession", &("plain", Value::from(""))).map_err(e)?;
        Ok(Store { conn, session })
    }

    /// The items kept under `name` that can be read without a password prompt.
    fn find(&self, name: &str) -> Result<Vec<OwnedObjectPath>, String> {
        let service = proxy(&self.conn, ROOT, "Service")?;
        let (open, locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) =
            service.call("SearchItems", &(attributes(name),)).map_err(e)?;
        if open.is_empty() && !locked.is_empty() {
            return Err(e("it is locked; unlock it and try again"));
        }
        Ok(open)
    }
}

fn proxy<'a>(conn: &Connection, path: &'a str, what: &str) -> Result<Proxy<'a>, String> {
    Proxy::new(conn, BUS, path, format!("org.freedesktop.Secret.{what}")).map_err(e)
}

fn attributes(name: &str) -> HashMap<&str, &str> {
    HashMap::from([("application", APP), ("name", name)])
}

pub fn stored(name: &str) -> Option<String> {
    let store = Store::open().ok()?;
    let item = store.find(name).ok()?.into_iter().next()?;
    let (_, _, value, _): Secret = proxy(&store.conn, item.as_str(), "Item")
        .ok()?
        .call("GetSecret", &(&store.session,))
        .ok()?;
    String::from_utf8(value).ok()
}

pub fn remove(name: &str) {
    let Ok(store) = Store::open() else { return };
    for item in store.find(name).unwrap_or_default() {
        if let Ok(item) = proxy(&store.conn, item.as_str(), "Item") {
            let _ = item.call::<_, _, OwnedObjectPath>("Delete", &());
        }
    }
}

pub fn save(name: &str, key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("the key is empty".into());
    }
    let store = Store::open()?;
    let label = format!("{APP}/{name}");
    let about: HashMap<&str, Value> = HashMap::from([
        ("org.freedesktop.Secret.Item.Label", Value::from(label)),
        ("org.freedesktop.Secret.Item.Attributes", Value::from(attributes(name))),
    ]);
    let secret = (&store.session, Vec::<u8>::new(), key.as_bytes(), "text/plain");
    let (item, prompt): (OwnedObjectPath, OwnedObjectPath) = proxy(&store.conn, STORE, "Collection")?
        .call("CreateItem", &(about, secret, true))
        .map_err(e)?;
    if item.as_ref() == ObjectPath::from_static_str_unchecked("/") {
        // shortcut: the store's own password prompt is not shown, add it when a user meets a locked store.
        let _ = prompt;
        return Err(e("it is locked; unlock it and try again"));
    }
    Ok(())
}
