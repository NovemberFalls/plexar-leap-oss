//! Installs newer versions by itself, when nobody is using Leap.

use std::time::Duration;

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use tauri::{AppHandle, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

const EVERY: Duration = Duration::from_secs(60 * 60);

/// Runs for as long as the app does, on a thread of its own.
pub fn keep(app: &AppHandle) {
    loop {
        // Offline, or a damaged download: the next round tries again.
        if let Ok(Some((new, file))) = tauri::async_runtime::block_on(newer(app)) {
            while app.state::<crate::Leap>().in_use() {
                std::thread::sleep(Duration::from_secs(5));
            }
            // Ends the app, which starts again as the new version.
            if let Err(e) = new.install(file) {
                eprintln!("update: {e}");
            }
        }
        std::thread::sleep(EVERY);
    }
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
    fn a_signature_is_for_one_version() {
        let text = "untrusted comment: file:PlexarLeapSetup_9.9.9.exe\nAAAA\n\
            trusted comment: timestamp:1\tfile:PlexarLeapSetup_0.6.0.exe\nBBBB\n";
        let signature = BASE64_STANDARD.encode(text);
        assert!(names(&signature, "PlexarLeapSetup_0.6.0.exe"));
        assert!(!names(&signature, "PlexarLeapSetup_9.9.9.exe"));
        assert!(!names("nonsense", "PlexarLeapSetup_0.6.0.exe"));
    }
}
