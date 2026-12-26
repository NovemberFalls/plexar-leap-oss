//! API keys: an environment variable, else the system's own key store, which
//! keeps them encrypted for this user.

pub fn get(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| stored(name))
}

#[cfg(target_os = "linux")]
pub use leap_linux::secret::{remove, save, stored};

#[cfg(not(any(windows, target_os = "linux")))]
fn stored(_: &str) -> Option<String> {
    None
}

#[cfg(windows)]
pub use win::{remove, save, stored};

#[cfg(windows)]
mod win {
    use windows::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
    };
    use windows::core::{HSTRING, PWSTR};

    fn target(name: &str) -> HSTRING {
        HSTRING::from(format!("Plexar Leap/{name}"))
    }

    pub fn stored(name: &str) -> Option<String> {
        let mut found: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: Windows fills `found`; it is copied, then freed once.
        unsafe {
            CredReadW(&target(name), CRED_TYPE_GENERIC, None, &mut found).ok()?;
            let c = &*found;
            let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec();
            CredFree(found as *const _);
            String::from_utf8(bytes).ok()
        }
    }

    pub fn remove(name: &str) {
        // SAFETY: a plain call; there may be no such key.
        let _ = unsafe { CredDeleteW(&target(name), CRED_TYPE_GENERIC, None) };
    }

    pub fn save(name: &str, key: &str) -> Result<(), String> {
        let (target, mut key) = (target(name), key.trim().as_bytes().to_vec());
        if key.is_empty() {
            return Err("the key is empty".into());
        }
        let c = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_ptr() as *mut _),
            CredentialBlobSize: key.len() as u32,
            CredentialBlob: key.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // SAFETY: every pointer outlives the call, which only reads them.
        unsafe { CredWriteW(&c, 0) }.map_err(|e| format!("Windows could not keep the key: {}", e.message()))
    }
}
