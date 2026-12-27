//! Installs newer versions by itself, when nobody is using Leap.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

const EVERY: Duration = Duration::from_secs(60 * 60);

/// Two installers at once would damage the program.
static INSTALLING: AtomicBool = AtomicBool::new(false);

/// Runs for as long as the app does, on a thread of its own.
pub fn keep(app: &AppHandle) {
    loop {
        // Offline, or a damaged download: the next round tries again.
        if let Ok(Some((new, file))) = tauri::async_runtime::block_on(newer(app)) {
            while app.state::<crate::Leap>().in_use() {
                std::thread::sleep(Duration::from_secs(5));
            }
            // Ends the app, which starts again as the new version.
            if let Err(e) = install(&new, file) {
                eprintln!("update: {e}");
            }
        }
        std::thread::sleep(EVERY);
    }
}

fn install(new: &Update, file: Vec<u8>) -> Result<(), String> {
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err("an update is being installed already".into());
    }
    let done = new.install(file).map_err(|e| e.to_string());
    INSTALLING.store(false, Ordering::SeqCst);
    done
}

/// The user asks for it. Ok: what to tell them.
pub async fn now(app: AppHandle) -> Result<String, String> {
    if cfg!(target_os = "linux") {
        return tauri::async_runtime::spawn_blocking(on_linux)
            .await
            .map_err(|e| e.to_string())?;
    }
    let Some((new, file)) = newer(&app).await.map_err(|e| format!("could not check: {e}"))? else {
        return Ok(concat!("You have the newest version, ", env!("CARGO_PKG_VERSION")).into());
    };
    if app.state::<crate::Leap>().working() {
        return Ok(format!(
            "Version {} is out. Leap is working: it installs it within an hour of being done",
            new.version
        ));
    }
    let _ = app.emit(
        "voice",
        json!({ "logged": format!("Installing {}. Leap starts again by itself", new.version) }),
    );
    install(&new, file)?;
    Ok(String::new())
}

/// Only the system may change the program there.
fn on_linux() -> Result<String, String> {
    let list = (ureq::get("https://leap.plexar.tech/latest.json").call())
        .and_then(|mut r| r.body_mut().read_to_string())
        .map_err(|e| format!("could not check: {e}"))?;
    let list: serde_json::Value = serde_json::from_str(&list).map_err(|e| format!("could not check: {e}"))?;
    let new = list["version"]
        .as_str()
        .ok_or("could not check: the list has no version")?;
    Ok(if later(new, env!("CARGO_PKG_VERSION")) {
        format!(
            "Version {new} is out. It comes with your system's updates. Now: sudo apt update && sudo apt install plexar-leap"
        )
    } else {
        concat!("You have the newest version, ", env!("CARGO_PKG_VERSION")).into()
    })
}

fn later(new: &str, old: &str) -> bool {
    let parts = |v: &str| v.split('.').map(|p| p.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
    parts(new) > parts(old)
}

async fn newer(app: &AppHandle) -> Result<Option<(Update, Vec<u8>)>, Box<dyn std::error::Error>> {
    let Some(new) = app.updater()?.check().await? else {
        return Ok(None);
    };
    // This checks who signed the file.
    let file = new.download(|_, _| {}, || {}).await?;
    if !names(&new.signature, &format!("PlexarLeapSetup_{}.exe", new.version)) {
        return Err("the download is another file or version".into());
    }
    Ok(Some((new, file)))
}

/// The signature covers the file's name, and that holds the version: an old
/// release cannot pose as a new one.
pub fn names(signature: &str, file: &str) -> bool {
    let text = BASE64_STANDARD.decode(signature.trim()).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let mut comments = text.lines().filter_map(|l| l.strip_prefix("trusted comment: "));
    comments
        .next()
        .is_some_and(|c| c.split('\t').any(|p| p.strip_prefix("file:") == Some(file)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_numbers() {
        assert!(later("0.9.10", "0.9.9") && later("1.0.0", "0.9.9"));
        assert!(!later("0.9.9", "0.9.9") && !later("0.9.9", "0.9.10"));
    }

    #[test]
    fn a_signature_is_for_one_version() {
        let text = "untrusted comment: file:PlexarLeapSetup_9.9.9.exe\nAAAA\n\
            trusted comment: timestamp:1\tfile:PlexarLeapSetup_0.6.0.exe\nBBBB\n";
        let signature = BASE64_STANDARD.encode(text);
        assert!(names(&signature, "PlexarLeapSetup_0.6.0.exe"));
        assert!(!names(&signature, "PlexarLeapSetup_9.9.9.exe"));
        assert!(!names("nonsense", "PlexarLeapSetup_0.6.0.exe"));
    }
}
