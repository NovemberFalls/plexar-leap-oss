//! Keeps a coding agent, and all it starts, from changing files outside the
//! folders made for it. Leap starts itself again with `--fence`, gives up the
//! right to write (low integrity) and then starts the agent, which inherits
//! that. Reading files and using the network still work.

use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

use crate::planner::quiet;

pub const FLAG: &str = "--fence";

/// Run by `main` before anything else. None: this is a normal start.
pub fn started() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next()? != FLAG {
        return None;
    }
    Some(run(args.collect()).unwrap_or_else(|e| {
        eprintln!("fence: {e}");
        1
    }))
}

fn run(args: Vec<OsString>) -> Result<i32, String> {
    let (exe, rest) = args.split_first().ok_or("nothing to start")?;
    lower()?;
    let status = quiet(Command::new(exe).args(rest)).status();
    Ok(status
        .map_err(|e| format!("{}: {e}", Path::new(exe).display()))?
        .code()
        .unwrap_or(1))
}

/// A command for `exe` that runs behind the fence.
pub fn command(exe: &Path) -> Result<Command, String> {
    let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    cmd.arg(FLAG).arg(exe);
    Ok(cmd)
}

/// Let what runs behind the fence write in this folder. It must still be
/// empty: what is made in it later inherits the mark.
pub fn open(dir: &Path) -> Result<(), String> {
    let icacls = Path::new(&std::env::var_os("SystemRoot").ok_or("no Windows folder")?).join("System32\\icacls.exe");
    let mut cmd = Command::new(icacls);
    cmd.arg(dir).args(["/setintegritylevel", "(OI)(CI)L"]);
    match quiet(&mut cmd).output() {
        Ok(o) if o.status.success() => Ok(()),
        _ => Err(format!("could not prepare {}", dir.display())),
    }
}

#[cfg(windows)]
fn lower() -> Result<(), String> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        CreateWellKnownSid, GetLengthSid, PSID, SECURITY_MAX_SID_SIZE, SID_AND_ATTRIBUTES, SetTokenInformation,
        TOKEN_ADJUST_DEFAULT, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel, WinLowLabelSid,
    };
    use windows::Win32::System::SystemServices::SE_GROUP_INTEGRITY;
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut sid = [0u8; SECURITY_MAX_SID_SIZE as usize];
    let mut size = sid.len() as u32;
    let psid = PSID(sid.as_mut_ptr().cast());
    let mut token = HANDLE::default();
    // SAFETY: every pointer is to a local that outlives the calls.
    unsafe {
        CreateWellKnownSid(WinLowLabelSid, None, Some(psid), &mut size).map_err(|e| e.message())?;
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_DEFAULT | TOKEN_QUERY, &mut token)
            .map_err(|e| e.message())?;
        let label = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES {
                Sid: psid,
                Attributes: SE_GROUP_INTEGRITY as u32,
            },
        };
        let size = size_of::<TOKEN_MANDATORY_LABEL>() as u32 + GetLengthSid(psid);
        let done = SetTokenInformation(token, TokenIntegrityLevel, (&raw const label).cast(), size);
        let _ = CloseHandle(token);
        done.map_err(|e| e.message())
    }
}

#[cfg(not(windows))]
fn lower() -> Result<(), String> {
    Err("only on Windows".into())
}
