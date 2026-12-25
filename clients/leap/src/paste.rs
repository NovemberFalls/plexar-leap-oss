//! Long text goes into a document by pasting it: typing takes 20 ms per
//! character. What was on the clipboard is put back.

use std::time::{Duration, Instant};

use leap_core::safety::EVENT_TAG;
use leap_windows::win::ax::text_before_caret;
use leap_windows::win::probe;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardFormatNameW,
    GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::w;

use crate::floor::clipboard_is_private;

/// Where Ctrl+V puts plain text into a document. Not terminals and remote
/// desktops: there it can run commands or land on another computer.
const APPS: &[&str] = &["winword", "powerpnt", "notepad", "wordpad", "onenote"];
const TEXT: u32 = 13;
/// Text, its older forms and its language: Windows makes them from each other.
const TEXTS: &[u32] = &[1, 7, TEXT, 16];
/// OLE's own marks around the same text; they mean nothing once it is put back.
const WRAPPING: &[&str] = &["DataObject", "Ole Private Data", "System.String"];
const LANDS: Duration = Duration::from_secs(10);

type Saved = Vec<(u32, Vec<u8>)>;

struct Open;

impl Open {
    fn new() -> Option<Open> {
        (0..10).find_map(|i| {
            std::thread::sleep(Duration::from_millis(if i == 0 { 0 } else { 30 }));
            // SAFETY: no window; closed again on drop.
            unsafe { OpenClipboard(None) }.ok().map(|()| Open)
        })
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: this thread opened it.
        let _ = unsafe { CloseClipboard() };
    }
}

/// What is on the clipboard, when all of it can be put back.
fn save(_: &Open) -> Option<Saved> {
    let mut out = Vec::new();
    let mut format = 0;
    loop {
        // SAFETY: the clipboard is open; memory is copied while it is locked.
        unsafe {
            format = EnumClipboardFormats(format);
            if format == 0 {
                return Some(out);
            }
            if !TEXTS.contains(&format) {
                let mut name = [0u16; 80];
                let n = GetClipboardFormatNameW(format, &mut name);
                let name = String::from_utf16_lossy(&name[..n.max(0) as usize]);
                if WRAPPING.contains(&name.as_str()) {
                    continue;
                }
                if !(name == "HTML Format" || name == "Rich Text Format" || name.starts_with("Chromium internal")) {
                    return None;
                }
            }
            let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
            let at = GlobalLock(memory) as *const u8;
            if at.is_null() {
                return None;
            }
            out.push((format, std::slice::from_raw_parts(at, GlobalSize(memory)).to_vec()));
            let _ = GlobalUnlock(memory);
        }
    }
}

fn put(_: &Open, all: &[(u32, Vec<u8>)]) -> Result<(), String> {
    let err = |e: windows::core::Error| format!("clipboard: {}", e.message());
    // SAFETY: the clipboard is open; each block is ours until Windows takes it.
    unsafe {
        EmptyClipboard().map_err(err)?;
        for (format, bytes) in all {
            let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)).map_err(err)?;
            let at = GlobalLock(memory) as *mut u8;
            if at.is_null() {
                let _ = GlobalFree(Some(memory));
                return Err("clipboard: no memory".into());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), at, bytes.len());
            let _ = GlobalUnlock(memory);
            if let Err(e) = SetClipboardData(*format, Some(HANDLE(memory.0))) {
                let _ = GlobalFree(Some(memory));
                return Err(err(e));
            }
        }
    }
    Ok(())
}

fn ours(text: &str) -> Saved {
    let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let wide: Vec<u8> = (text.encode_utf16().chain([0])).flat_map(u16::to_le_bytes).collect();
    // SAFETY: constant names.
    let (history, cloud) = unsafe {
        (
            RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")),
            RegisterClipboardFormatW(w!("CanUploadToCloudClipboard")),
        )
    };
    let mut out = vec![(TEXT, wide)];
    out.extend(
        [history, cloud]
            .into_iter()
            .filter(|f| *f != 0)
            .map(|f| (f, vec![0; 4])),
    );
    out
}

fn letters(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Whether the cursor stands right after `end`. None: that cannot be read.
fn after(pid: u32, end: &str) -> Option<bool> {
    Some(letters(&text_before_caret(pid, 200)?).ends_with(end))
}

/// `typed` is not in `there`, the text before the cursor: the end of `there`.
/// Capitals do not count, as Word corrects them.
fn differs(there: &str, typed: &str) -> Option<String> {
    let plain = |s: &str| letters(s).to_lowercase();
    let typed: Vec<char> = plain(typed).chars().collect();
    let end: String = typed[typed.len().saturating_sub(60)..].iter().collect();
    if end.is_empty() || plain(there).contains(&end) {
        return None;
    }
    let there: Vec<char> = there.chars().collect();
    Some(there[there.len().saturating_sub(80)..].iter().collect())
}

/// Whether `typed` stands before the cursor. Err: what stands there instead, empty when that cannot be told.
pub fn arrived(hwnd: isize, typed: &str) -> Result<(), String> {
    let pid = probe::owner_of(probe::hwnd(hwnd)).0;
    let until = Instant::now() + Duration::from_secs(1);
    loop {
        let there = text_before_caret(pid, 200).ok_or("")?;
        let Some(there) = differs(&there, typed) else {
            return Ok(());
        };
        if Instant::now() > until {
            return Err(there.trim().into());
        }
        std::thread::sleep(Duration::from_millis(80));
    }
}

fn press_paste() {
    let key = |k: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: k,
                dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
                dwExtraInfo: EVENT_TAG as usize,
                ..Default::default()
            },
        },
    };
    let keys = [
        key(VK_CONTROL, false),
        key(VK_V, false),
        key(VK_V, true),
        key(VK_CONTROL, true),
    ];
    // SAFETY: a slice of fully initialized INPUT records.
    unsafe { SendInput(&keys, size_of::<INPUT>() as i32) };
}

/// Paste into the window in front. Ok(false): type it instead, nothing was done.
pub fn paste(hwnd: isize, app: &str, text: &str) -> Result<bool, String> {
    let all = letters(text);
    let end: String = all.chars().skip(all.chars().count().saturating_sub(60)).collect();
    // Word's own file is called WINWORD.EXE.
    let app = app.to_lowercase();
    if !APPS.contains(&app.trim_end_matches(".exe")) || end.is_empty() || clipboard_is_private() {
        return Ok(false);
    }
    // Without this nobody could tell when the app has taken the text.
    let pid = probe::owner_of(probe::hwnd(hwnd)).0;
    if after(pid, &end) != Some(false) {
        return Ok(false);
    }
    let saved = {
        let Some(open) = Open::new() else { return Ok(false) };
        let Some(saved) = save(&open) else { return Ok(false) };
        if put(&open, &ours(text)).is_err() {
            let _ = put(&open, &saved);
            return Ok(false);
        }
        saved
    };
    // SAFETY: plain reads.
    let (mark, front) = unsafe { (GetClipboardSequenceNumber(), GetForegroundWindow().0 as isize) };
    let mut landed = false;
    if front == hwnd {
        press_paste();
        let until = Instant::now() + LANDS;
        while !landed && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(80));
            landed = after(pid, &end) == Some(true);
        }
    }
    // Somebody copied something meanwhile: that stays.
    // SAFETY: a plain read.
    if unsafe { GetClipboardSequenceNumber() } == mark
        && let Some(open) = Open::new()
    {
        let _ = put(&open, &saved);
    }
    match (front == hwnd, landed) {
        (true, true) => Ok(true),
        (true, false) => Err("the pasted text is not in the document; look before you write it again".into()),
        (false, _) => Err("another window came to the front".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// Overwrites the clipboard for a moment: `cargo test -- --ignored`.
    #[test]
    #[ignore = "uses the real clipboard"]
    fn the_clipboard_comes_back_and_a_picture_is_never_lost() {
        let first = save(&Open::new().unwrap());
        put(&Open::new().unwrap(), &ours("a\nb")[..1]).unwrap();
        let text = save(&Open::new().unwrap()).unwrap();
        assert_eq!(text[0].0, TEXT);
        put(&Open::new().unwrap(), &ours("other")).unwrap();
        put(&Open::new().unwrap(), &text).unwrap();
        assert_eq!(save(&Open::new().unwrap()).unwrap()[0], text[0]);
        put(&Open::new().unwrap(), &[(8, vec![0; 64])]).unwrap();
        assert!(save(&Open::new().unwrap()).is_none());
        put(&Open::new().unwrap(), &first.unwrap_or_default()).unwrap();
    }
}
