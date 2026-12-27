//! The user-input monitor: WH_KEYBOARD_LL and WH_MOUSE_LL on a thread of its
//! own with a message loop. Every event is passed on (CallNextHookEx), except
//! the key to talk when the app asked for that (`hide_talk_key`); a copy
//! goes to the session through a channel, via [`crate::hooks`]. Esc twice
//! stops everything; other user input while the agent works takes over.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use leap_core::safety::UserEvent;
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT, PostThreadMessageW,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_QUIT,
};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, SendInput, VK_RCONTROL,
};

use crate::hooks::{self, Pumped};
use crate::keys::EXTRA_INFO;

static SINK: OnceLock<Mutex<Option<Sender<UserEvent>>>> = OnceLock::new();
/// Set when GetMessageW fails on the hook thread (the hooks are gone).
static LOST: AtomicBool = AtomicBool::new(false);
static CLOCK: OnceLock<Instant> = OnceLock::new();

fn now() -> f64 {
    CLOCK.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// Key or button presses and scrolls by the user (not the agent's own
/// tagged input), counted on the hook thread. Drive mode reads it between
/// typed characters to stop a long line at once (`keys::TypingWatch`); the
/// events still go to the session, which decides Esc twice or a takeover.
static USER_INPUT: AtomicU64 = AtomicU64::new(0);

/// The user-input count; `u64::MAX` once the hooks are lost (Esc twice can
/// no longer be seen, so typing stops).
pub fn user_input_count() -> u64 {
    if LOST.load(Ordering::SeqCst) {
        return u64::MAX;
    }
    USER_INPUT.load(Ordering::SeqCst)
}

/// While the agent works, only Leap sees the key to talk: apps would take what the agent types for shortcuts.
static HIDE: AtomicBool = AtomicBool::new(false);
/// That key is held, and nobody else knows.
static HELD: AtomicBool = AtomicBool::new(false);
/// The monitor stops: the key goes to everybody again.
static ENDING: AtomicBool = AtomicBool::new(false);

pub fn hide_talk_key() {
    HIDE.store(true, Ordering::SeqCst);
}

pub fn talk_key_held() -> bool {
    HELD.load(Ordering::SeqCst)
}

/// Press or release the key to talk for the other apps. The hook knows it by the tag.
fn show_talk_key(down: bool) {
    let up = if down { KEYBD_EVENT_FLAGS(0) } else { KEYEVENTF_KEYUP };
    let key = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VK_RCONTROL,
                wScan: 0x1D,
                dwFlags: KEYEVENTF_EXTENDEDKEY | up,
                time: 0,
                dwExtraInfo: EXTRA_INFO,
            },
        },
    };
    // SAFETY: one fully initialized INPUT record.
    unsafe { SendInput(&[key], size_of::<INPUT>() as i32) };
}

fn forward(e: Option<UserEvent>) {
    if let Some(e) = &e
        && hooks::counts_as_user_input(e)
    {
        USER_INPUT.fetch_add(1, Ordering::SeqCst);
    }
    if let (Some(e), Some(sink)) = (e, SINK.get())
        && let Ok(guard) = sink.lock()
        && let Some(tx) = guard.as_ref()
    {
        let _ = tx.send(e);
    }
}

unsafe extern "system" fn keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, lparam points to a KBDLLHOOKSTRUCT.
        let k = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if k.vkCode == hooks::VK_RCONTROL && k.dwExtraInfo != EXTRA_INFO {
            if !matches!(wparam.0 as u32, hooks::WM_KEYDOWN | hooks::WM_SYSKEYDOWN) {
                HELD.store(false, Ordering::SeqCst);
            } else if HIDE.load(Ordering::SeqCst) && !ENDING.load(Ordering::SeqCst) {
                HELD.store(true, Ordering::SeqCst);
                return LRESULT(1);
            }
        }
        forward(hooks::keyboard(wparam.0 as u32, k.vkCode, k.dwExtraInfo, now()));
    }
    // SAFETY: passes the event on.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, lparam points to an MSLLHOOKSTRUCT.
        let m = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        forward(hooks::mouse(wparam.0 as u32, m.dwExtraInfo, now()));
    }
    // SAFETY: as above.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

pub struct Monitor {
    rx: Receiver<UserEvent>,
    thread: u32,
}

impl Monitor {
    /// Install both hooks. One monitor per process.
    pub fn start() -> Result<Monitor, String> {
        let (tx, rx) = channel();
        let sink = SINK.get_or_init(|| Mutex::new(None));
        *sink.lock().map_err(|_| "monitor: poisoned")? = Some(tx);
        now();
        let (ready_tx, ready_rx) = channel::<Result<u32, String>>();
        std::thread::Builder::new()
            .name("plexar-leap-input-monitor".into())
            .spawn(move || {
                // SAFETY: hooks are installed and removed on this thread, which
                // runs the message loop they need.
                unsafe {
                    let module = GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0));
                    let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), module, 0);
                    let ms = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), module, 0);
                    let (kb, ms) = match (kb, ms) {
                        (Ok(kb), Ok(ms)) => (kb, ms),
                        (kb, ms) => {
                            if let Ok(h) = kb {
                                let _ = UnhookWindowsHookEx(h);
                            }
                            if let Ok(h) = ms {
                                let _ = UnhookWindowsHookEx(h);
                            }
                            let _ = ready_tx.send(Err("monitor: cannot install the low-level hooks".into()));
                            return;
                        }
                    };
                    let _ = ready_tx.send(Ok(GetCurrentThreadId()));
                    let mut msg = MSG::default();
                    loop {
                        match hooks::pumped(GetMessageW(&mut msg, None, 0, 0).0) {
                            Pumped::Message => {
                                let _ = TranslateMessage(&msg);
                                DispatchMessageW(&msg);
                            }
                            Pumped::Quit => break,
                            Pumped::Failed => {
                                // Never spin on -1: end the loop and stop the session.
                                LOST.store(true, Ordering::SeqCst);
                                break;
                            }
                        }
                    }
                    let _ = UnhookWindowsHookEx(kb);
                    let _ = UnhookWindowsHookEx(ms);
                }
            })
            .map_err(|e| format!("monitor: {e}"))?;
        let thread = ready_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "monitor: hook thread did not start")??;
        ENDING.store(false, Ordering::SeqCst);
        // SAFETY: a plain query.
        if HIDE.load(Ordering::SeqCst) && unsafe { GetAsyncKeyState(i32::from(VK_RCONTROL.0)) } < 0 {
            HELD.store(true, Ordering::SeqCst);
            show_talk_key(false);
        }
        Ok(Monitor { rx, thread })
    }

    /// Everything the user did since the last call. If the hook thread died,
    /// Esc twice can no longer be seen: report it as pressed (fail-safe).
    pub fn drain(&self) -> Vec<UserEvent> {
        let mut events: Vec<UserEvent> = self.rx.try_iter().collect();
        if LOST.swap(false, Ordering::SeqCst) {
            events.extend(hooks::hooks_lost(now()));
        }
        events
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        if let Some(sink) = SINK.get()
            && let Ok(mut g) = sink.lock()
        {
            *g = None;
        }
        // Still held: the others learn of it before the hook goes, and whoever listens sees no gap.
        ENDING.store(true, Ordering::SeqCst);
        if HELD.load(Ordering::SeqCst) {
            show_talk_key(true);
            std::thread::sleep(Duration::from_millis(20));
            if !HELD.swap(false, Ordering::SeqCst) {
                show_talk_key(false); // released meanwhile
            }
        }
        // SAFETY: ends the hook thread's message loop; it unhooks itself.
        unsafe {
            let _ = PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;

    fn press(key: VIRTUAL_KEY, up: bool) {
        let up = if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) };
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key,
                    wScan: 0x1D,
                    dwFlags: KEYEVENTF_EXTENDEDKEY | up,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        // SAFETY: one fully initialized INPUT record.
        unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
        std::thread::sleep(Duration::from_millis(60));
    }

    /// (Leap sees the key held, everybody sees it held)
    fn seen() -> (bool, bool) {
        // SAFETY: a plain query.
        (
            talk_key_held(),
            unsafe { GetAsyncKeyState(i32::from(VK_RCONTROL.0)) } < 0,
        )
    }

    #[test]
    #[ignore = "presses right Ctrl on the real desktop"]
    fn only_leap_sees_the_talk_key_while_it_works() {
        hide_talk_key();
        press(VK_RCONTROL, false);
        assert_eq!(seen(), (false, true), "no monitor");
        for _ in 0..3 {
            let m = Monitor::start().unwrap();
            std::thread::sleep(Duration::from_millis(60));
            assert_eq!(seen(), (true, false), "held when the work began");
            press(VK_RCONTROL, false); // it repeats
            assert_eq!(seen(), (true, false));
            drop(m);
            assert_eq!(seen(), (false, true), "still held when the work ends");
        }
        let m = Monitor::start().unwrap();
        press(VK_RCONTROL, true);
        assert_eq!(seen(), (false, false), "released during the work");
        press(VK_RCONTROL, false);
        assert_eq!(seen(), (true, false), "pressed during the work");
        press(VK_RCONTROL, true);
        drop(m);
        assert_eq!(seen(), (false, false), "nothing stays down");
    }
}
