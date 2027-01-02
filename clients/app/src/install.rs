//! Gets Plexar Harness, when the user says yes to it.

use std::io::Read;
use std::process::Command;
use std::time::Duration;

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use minisign_verify::{PublicKey, Signature};
use plexar_leap::agent;
use serde_json::Value;

use crate::update::names;

const LATEST: &str = "https://downloads.plexar.tech/harness/latest.json";
const FROM: &str = "https://downloads.plexar.tech/harness/windows/";
/// As in Harness 0.5.4's `tauri.conf.json` (key rotated on 2026-12-26).
const SIGNER: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDk2QTEzNDQ1NDQ1QjlERUQKUldUdG5WdEVSVFNobGxvRzFZMjBGUHVOWHVUMlNQdDgxRjYxajJBVXo3amp5eG1TekZTeXM5Y2MK";
const LARGEST: u64 = 600 << 20;

fn text(base64: &str) -> Result<String, String> {
    let bytes = BASE64_STANDARD.decode(base64.trim()).map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

/// Who signed it, and that it is this file: its name holds the version.
fn check(file: &[u8], name: &str, signature: &str) -> Result<(), String> {
    let bad = |e: minisign_verify::Error| format!("the download is not from Plexar: {e}");
    let signed = Signature::decode(&text(signature)?).map_err(bad)?;
    let signer = PublicKey::decode(&text(SIGNER)?).map_err(bad)?;
    signer.verify(file, &signed, false).map_err(bad)?;
    if names(signature, name) {
        Ok(())
    } else {
        Err("the download is another file or version".into())
    }
}

/// Download, check and install it. `tell` gets the percentage.
pub fn harness(tell: &dyn Fn(u64)) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("there is no Plexar Harness for Linux yet".into());
    }
    let http: ureq::Agent = (ureq::Agent::config_builder())
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(30 * 60)))
        .https_only(true)
        .build()
        .into();
    let net = |e: ureq::Error| format!("could not download Plexar Harness: {e}");
    let latest: Value = (http.get(LATEST).call().map_err(net)?.body_mut().read_json()).map_err(net)?;
    let about = &latest["platforms"]["windows-x86_64"];
    let (url, signature) = (about["url"].as_str(), about["signature"].as_str());
    let (url, signature) = url.zip(signature).ok_or("there is no Plexar Harness for Windows now")?;
    let name = (url.strip_prefix(FROM))
        .filter(|n| n.ends_with(".exe") && !n.contains(['/', '\\', ':']))
        .ok_or("the address of Plexar Harness is not the expected one")?;
    let mut answer = http.get(url).call().map_err(net)?;
    let size = answer.body().content_length().unwrap_or(0);
    let mut from = answer.body_mut().with_config().limit(LARGEST).reader();
    let (mut file, mut part, mut shown) = (Vec::new(), vec![0; 1 << 18], 101);
    loop {
        let n = from
            .read(&mut part)
            .map_err(|e| format!("the download broke off: {e}"))?;
        if n == 0 {
            break;
        }
        file.extend_from_slice(&part[..n]);
        let now = file.len() as u64 * 100 / size.max(file.len() as u64);
        if now != shown {
            shown = now;
            tell(now);
        }
    }
    check(&file, name, signature)?;
    let dir = std::env::temp_dir().join(format!("leap-harness-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let exe = dir.join(name);
    let ran = std::fs::write(&exe, &file).and_then(|()| Command::new(&exe).arg("/S").status());
    let _ = std::fs::remove_dir_all(&dir);
    match ran {
        Ok(s) if s.success() && agent::harness().is_some() => Ok(()),
        Ok(s) => Err(format!("the installation of Plexar Harness did not finish ({s})")),
        Err(e) => Err(format!("could not start the installation: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_plexar_did_not_sign_is_refused() {
        assert!(PublicKey::decode(&text(SIGNER).unwrap()).is_ok());
        // The signature of the real 0.5.4, for other bytes.
        let signature = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVUdG5WdEVSVFNobG8yYnRPZGhpUHJHK1lOY1hJbThBMHNzQk0zdExxNUdEbGo1QVJCRzYwTzUwTmMvV3RXT2dsSVF0NldTaFRQMTRueXBINVpReUh2QmFIazkyMFBrSUFnPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4MjY5OTY1CWZpbGU6UGxleGFySGFybmVzc18wLjUuNF94NjQtc2V0dXAuZXhlCis1Lzk4OGsyeFA5NlI5WDZLVzJoNU1qdmJnSjBNUTFwVE1OZmszaUtYYnhacVJ4bzNaT1p5Y3hUVGNTdU1oWDAxL1lvYTdzRjdsdlduaUFxdXZtdkJ3PT0K";
        let e = check(b"something else", "PlexarHarness_0.5.4_x64-setup.exe", signature).unwrap_err();
        assert!(e.contains("not from Plexar"), "{e}");
    }

    /// Changes this computer: set `DSH_HOME` to keep a checkout's profiles out of it, uninstall afterwards.
    #[test]
    #[ignore = "installs Plexar Harness"]
    fn installs_the_harness() {
        harness(&|part| {
            if part % 25 == 0 {
                println!("{part}%");
            }
        })
        .unwrap();
        assert!(agent::harness().unwrap().join("node/node.exe").is_file());
    }

    /// `LEAP_HARNESS_FILE`: the real 0.5.3 installer.
    #[test]
    #[ignore = "needs the installer"]
    fn the_real_installer_is_accepted_under_its_own_name_only() {
        let file = std::fs::read(std::env::var("LEAP_HARNESS_FILE").unwrap()).unwrap();
        let signature = std::env::var("LEAP_HARNESS_SIG").unwrap();
        check(&file, "PlexarHarness_0.5.3_x64-setup.exe", &signature).unwrap();
        assert!(check(&file, "PlexarHarness_0.5.4_x64-setup.exe", &signature).is_err());
    }
}
