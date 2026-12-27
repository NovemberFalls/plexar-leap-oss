//! Speak a task: microphone in, English text out, on this computer only.
//! Sound is kept in memory for one request and never written or sent.
//!
//! The speech engine is transcribe.cpp 0.6 (MIT), a prebuilt library loaded
//! when it is first used. It runs on any graphics card, else on the processor.

use std::path::{Path, PathBuf};

/// Samples per second the engine wants.
pub const RATE: usize = 16_000;
/// The microphone is judged in pieces of 20 ms.
const PIECE: usize = RATE / 50;

/// The model, pinned to one commit, by size and sha256.
pub const MODEL: &str = "cohere-transcribe-2.0-Q8_0.gguf";
pub const MODEL_SIZE: u64 = 2_352_361_856;
const MODEL_SHA: &str = "5541edf296d1c2eac72aa299d653ad750dc1161c8986e1a3df560c3f1507d9ca";
const MODEL_URL: &str = "https://huggingface.co/handy-computer/cohere-transcribe-2.0-gguf/resolve/c5ee570b152bafdede71a08da15a10526d889209/cohere-transcribe-2.0-Q8_0.gguf";

pub fn model_path() -> Option<PathBuf> {
    Some(leap_core::consent::default_path()?.with_file_name("voice").join(MODEL))
}

/// The model is here and whole: it gets its name only after its checksum.
pub fn have_model() -> bool {
    model_path().is_some_and(|p| p.is_file())
}

/// Get the model once. `progress` gets the bytes so far; false cancels.
pub fn download(progress: &mut dyn FnMut(u64) -> bool) -> Result<(), String> {
    let to = model_path().ok_or("no home folder")?;
    fetch(MODEL_URL, MODEL_SHA, MODEL_SIZE, &to, progress)
}

pub fn fetch(url: &str, sha: &str, size: u64, to: &Path, progress: &mut dyn FnMut(u64) -> bool) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};
    let part = to.with_extension("part");
    let err = |e: &dyn std::fmt::Display| format!("the speech model could not be downloaded: {e}");
    std::fs::create_dir_all(to.parent().ok_or("no folder")?).map_err(|e| err(&e))?;
    // shortcut: a broken download starts over, resume when people hit that.
    let mut body = ureq::get(url).call().map_err(|e| err(&e))?.into_body();
    let mut from = body.with_config().limit(size + 1).reader();
    let mut file = std::fs::File::create(&part).map_err(|e| err(&e))?;
    let (mut sum, mut got, mut buf) = (Sha256::new(), 0u64, vec![0u8; 1 << 20]);
    let whole = loop {
        let n = match from.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) => n,
            Err(e) => break Err(err(&e)),
        };
        sum.update(&buf[..n]);
        if let Err(e) = file.write_all(&buf[..n]) {
            break Err(err(&e));
        }
        got += n as u64;
        if !progress(got) {
            break Err("stopped by you".into());
        }
    };
    drop(file);
    let hex: String = sum.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let done = whole.and_then(|()| match hex == sha {
        true => std::fs::rename(&part, to).map_err(|e| err(&e)),
        false => Err("the speech model arrived damaged. Try again.".into()),
    });
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}

/// Decides from loudness alone when a person has finished talking.
/// shortcut: loudness only, use a voice detector if noise keeps it listening.
struct Ear {
    /// How loud the room is without speech.
    room: f32,
    loud: u32,
    quiet: u32,
    /// Pieces since the talking began.
    pieces: u32,
}

impl Ear {
    const TALKING: u32 = 6; // 0.12 s: longer than a click
    const BREATH: u32 = 25; // 0.5 s: enough after a whole command
    const PAUSE: u32 = 45; // 0.9 s
    const LONGEST: u32 = 9000; // 3 minutes

    fn new() -> Self {
        Ear {
            room: 0.01,
            loud: 0,
            quiet: 0,
            pieces: 0,
        }
    }

    /// True: the person has said something and stopped.
    fn hear(&mut self, level: f32) -> bool {
        let talking = self.loud >= Self::TALKING;
        if level > (self.room * 3.0).max(0.002) {
            self.loud += 1;
            self.quiet = 0;
        } else {
            self.quiet += 1;
            if !talking {
                self.loud = 0;
            }
        }
        self.pieces = if self.loud == 0 { 0 } else { self.pieces + 1 };
        // Falls to a quieter room at once, rises to a louder one slowly.
        self.room = level.max(0.0001).min(self.room * 1.002);
        self.loud >= Self::TALKING && (self.quiet >= Self::PAUSE || self.pieces >= Self::LONGEST)
    }
}

/// What was said without Leap's name in front, and whether the name was there.
pub(crate) fn called(said: &str) -> (bool, &str) {
    let said = said.trim();
    let mut rest = said;
    // "Hey Leap", "Plexar Leap": the name is the first or the second word.
    for i in 0..2 {
        let end = rest.find(|c: char| !c.is_alphanumeric()).unwrap_or(rest.len());
        let word = rest[..end].to_lowercase();
        let after = rest[end..].trim_start_matches(|c: char| !c.is_alphanumeric());
        match word.as_str() {
            "leap" | "leep" | "leaps" => return (true, after),
            "hey" | "hi" | "ok" | "okay" | "plexar" if i == 0 => rest = after,
            _ => break,
        }
    }
    (false, said)
}

/// The request in what was said while the key was held.
pub fn request(said: &str) -> Option<&str> {
    let rest = called(said).1;
    rest.chars().any(char::is_alphanumeric).then_some(rest)
}

/// What something heard by the open microphone means.
#[derive(Debug, PartialEq)]
pub enum Heard<'a> {
    Nothing,
    /// The conversation begins, perhaps with a first request.
    Wake(Option<&'a str>),
    Sleep,
    Task(&'a str),
    /// "Log error", and what went wrong if that was said too.
    Report(&'a str),
}

/// "Log error: it typed in the wrong box": what comes after "log error".
pub fn report(said: &str) -> Option<&str> {
    let said = called(said).1;
    let lower = said.to_ascii_lowercase();
    let start = [
        "log error",
        "log an error",
        "log the error",
        "log this error",
        "report error",
        "report an error",
    ];
    let rest = &said[start.iter().find(|s| lower.starts_with(**s))?.len()..];
    // "Log errors to a file" is something else.
    (!rest.starts_with(char::is_alphanumeric)).then(|| rest.trim_start_matches(|c: char| !c.is_alphanumeric()))
}

/// Nothing more has to follow: Leap need not wait for the rest.
pub fn whole(said: &str, awake: bool) -> bool {
    if is_thanks(said) {
        return true;
    }
    match converse(said, awake) {
        Heard::Wake(None) | Heard::Sleep => true,
        Heard::Wake(Some(task)) | Heard::Task(task) => crate::quick::parse(task).is_some(),
        Heard::Nothing => is_stop(said),
        Heard::Report(_) => false,
    }
}

/// The name begins and ends a conversation; in between it is not needed.
pub fn converse(said: &str, awake: bool) -> Heard<'_> {
    let (named, rest) = called(said);
    let words: Vec<String> = (rest.split(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let words = words.join(" ");
    let off = matches!(words.as_str(), "go to sleep" | "stop listening")
        || (named && matches!(words.as_str(), "" | "off" | "turn off" | "sleep" | "goodbye"));
    if let Some(what) = report(said).filter(|_| awake || named) {
        return Heard::Report(what);
    }
    match (awake, named) {
        (false, false) => Heard::Nothing,
        (false, true) => match words.as_str() {
            "" | "on" | "turn on" | "wake up" | "start listening" => Heard::Wake(None),
            _ if off || is_stop(said) => Heard::Nothing,
            _ => Heard::Wake(Some(rest)),
        },
        (true, _) if off => Heard::Sleep,
        (true, true) if matches!(words.as_str(), "on" | "turn on" | "wake up" | "start listening") => Heard::Nothing,
        // Sounds people make, and what the engine makes of noise.
        (true, _) => match words.as_str() {
            "" | "um" | "uh" | "hm" | "hmm" | "mm" | "oh" | "you" | "ok" | "okay" | "thanks" | "thank you" | "bye" => {
                Heard::Nothing
            }
            _ if is_stop(said) => Heard::Nothing,
            _ => Heard::Task(rest),
        },
    }
}

/// "Check for updates", "update yourself": about Leap, not about Windows or another app.
pub fn is_update(said: &str) -> bool {
    let said = called(said).1.to_lowercase();
    let words: Vec<_> = (said.split(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty() && !matches!(*w, "please" | "can" | "could" | "you" | "now" | "plexar"))
        .collect();
    matches!(
        words.join(" ").as_str(),
        "check for updates"
            | "check for an update"
            | "check for leap updates"
            | "check for updates for leap"
            | "update leap"
            | "update yourself"
    )
}

/// "Thanks", "great, thank you", "that's all": the user is done with the answer.
pub fn is_thanks(said: &str) -> bool {
    let said = called(said).1.to_lowercase().replace('\u{2019}', "'");
    let words: Vec<_> = (said.split(|c: char| !c.is_alphanumeric() && c != '\''))
        .filter(|w| !w.is_empty())
        .collect();
    const POLITE: &[&str] = &[
        "thanks", "thank", "you", "leap", "ok", "okay", "great", "perfect", "good", "nice", "cool", "awesome", "got",
        "it", "that's", "that", "is", "all", "so", "very", "much", "a", "lot", "for", "now", "bye",
    ];
    let text = words.join(" ");
    let done = words.iter().any(|w| matches!(*w, "thanks" | "thank"))
        || ["that's all", "that is all", "close the answer"]
            .iter()
            .any(|s| text.ends_with(s));
    done && (text == "close the answer" || words.iter().all(|w| POLITE.contains(w)))
}

/// "Close it", "read it aloud": said to an answer that is shown or offered, not to the computer.
pub fn to_answer(said: &str, shown: bool, asked: bool) -> Option<&'static str> {
    let said = called(said).1.to_lowercase();
    let words: Vec<_> = (said.split(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty() && !matches!(*w, "please" | "now" | "ok" | "okay"))
        .collect();
    // Leap's own question is only a line in the bar, but people call it a message and close it.
    if let ["close" | "dismiss" | "hide", rest @ ..] = &words[..]
        && let [thing] | ["the" | "this" | "that" | "your", thing] = rest
        && matches!(*thing, "message" | "messages" | "question" | "notification" | "popup")
    {
        return (shown || asked).then_some("close");
    }
    let what = match words.join(" ").as_str() {
        "close" | "close it" | "close that" | "close this" | "close the answer" | "close the text" | "dismiss"
        | "hide it" | "never mind" => "close",
        "quiet" | "be quiet" | "stop talking" | "stop reading" | "silence" => "quiet",
        "read it" | "read it aloud" | "read it to me" | "read the answer" => "read",
        "show it" | "show me" | "show the answer" => "show",
        _ => return None,
    };
    shown.then_some(what)
}

/// The answer to a question of Leap. None: these words are something else.
pub fn to_yes_no(said: &str) -> Option<bool> {
    let said = called(said).1.to_lowercase().replace(['\'', '\u{2019}'], "");
    let words: Vec<_> = (said.split(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .collect();
    if matches!(words.first()?, &"no" | &"nope" | &"dont" | &"cancel" | &"never") || words.starts_with(&["do", "not"]) {
        return Some(false);
    }
    let yes = [
        "yes",
        "yeah",
        "yep",
        "yup",
        "sure",
        "ok",
        "okay",
        "allow",
        "confirm",
        "confirmed",
        "correct",
    ];
    let more = [
        "it", "that", "please", "go", "ahead", "do", "now", "leap", "send", "thanks", "you", "can",
    ];
    let begins = yes.contains(&words[0])
        || ["go ahead", "do it", "send it"]
            .iter()
            .any(|b| words.join(" ").starts_with(b));
    (begins && words.iter().all(|w| yes.contains(w) || more.contains(w))).then_some(true)
}

/// "Stop", said while Leap works.
pub fn is_stop(said: &str) -> bool {
    let words = request(said).unwrap_or("").to_lowercase();
    let words: Vec<_> = words
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    words.len() <= 3 && matches!(words.first(), Some(&"stop" | &"cancel"))
}

/// The last word asks for more.
fn unfinished(said: &str) -> bool {
    let last = said.trim_end_matches(|c: char| !c.is_alphanumeric()).rsplit(' ').next();
    let last = last.unwrap_or("").to_lowercase();
    [
        "and", "then", "the", "a", "to", "with", "or", "but", "also", "so", "in", "called", "is", "of", "for", "from",
        "about", "my", "i", "an",
    ]
    .contains(&last.as_str())
}

pub fn loudness(piece: &[f32]) -> f32 {
    (piece.iter().map(|s| s * s).sum::<f32>() / piece.len().max(1) as f32).sqrt()
}

#[cfg(any(windows, target_os = "linux"))]
pub use engine::Engine;
#[cfg(target_os = "linux")]
pub use linux::{Mic, talk_key, talk_key as talk_key_shows, typing};
#[cfg(windows)]
pub use win::{Mic, talk_key, talk_key_shows, typing};

/// The text of long speech, made piece by piece: the engine loses words in long sound, and each look at speech that
/// still grows would take longer than the one before.
#[derive(Default)]
pub struct Long {
    done: usize,
    text: String,
}

impl Long {
    const PIECE: usize = RATE * 12;

    pub fn text(
        &mut self,
        sound: &[f32],
        text: &mut dyn FnMut(&[f32]) -> Result<String, String>,
    ) -> Result<String, String> {
        if sound.len() < self.done {
            *self = Long::default();
        }
        // More than a piece, so that the cut is not at the word being said now.
        while sound.len() - self.done > Self::PIECE + RATE * 2 {
            let cut = self.done + quietest(&sound[self.done..self.done + Self::PIECE], Self::PIECE / 2);
            let part = text(&sound[self.done..cut])?;
            self.add(&part);
            self.done = cut;
        }
        let rest = text(&sound[self.done..])?;
        let mut all = Long {
            done: 0,
            text: self.text.clone(),
        };
        all.add(&rest);
        Ok(all.text)
    }

    fn add(&mut self, part: &str) {
        if !self.text.is_empty() && !part.is_empty() {
            self.text.push(' ');
        }
        self.text.push_str(part);
    }
}

/// The middle of the quietest 0.2 s after `from`: a pause between words.
fn quietest(sound: &[f32], from: usize) -> usize {
    const STEP: usize = RATE / 20;
    let of = |at: &usize| loudness(&sound[*at..*at + STEP * 4]);
    (from..sound.len() - STEP * 4)
        .step_by(STEP)
        .min_by(|a, b| of(a).total_cmp(&of(b)))
        .map_or(sound.len(), |at| at + STEP * 2)
}

/// Shows the sound so far while somebody talks, about every 0.7 s, until the answer is that it is no use.
/// On a slow computer less often, and not at all when a look takes so long that sound would be lost meanwhile.
struct Peek {
    next: std::time::Instant,
    on: bool,
}

impl Default for Peek {
    fn default() -> Self {
        Peek {
            next: std::time::Instant::now(),
            on: true,
        }
    }
}

impl Peek {
    const EVERY: std::time::Duration = std::time::Duration::from_millis(700);

    fn look(&mut self, all: &[f32], so_far: &mut dyn FnMut(&[f32]) -> bool) {
        let begun = std::time::Instant::now();
        if !self.on || all.len() < RATE * 3 / 2 || begun < self.next {
            return;
        }
        self.on = so_far(all);
        let took = begun.elapsed();
        self.on &= took < std::time::Duration::from_secs(2);
        self.next = std::time::Instant::now() + Self::EVERY.max(took * 2);
    }
}

#[cfg(any(windows, target_os = "linux"))]
impl Mic {
    /// What is said while `held`, at most 3 minutes of it. `so_far`: see `Peek`.
    pub fn while_held(
        &mut self,
        held: &dyn Fn() -> bool,
        level: &mut dyn FnMut(f32),
        so_far: &mut dyn FnMut(&[f32]) -> bool,
    ) -> Result<Vec<f32>, String> {
        let (mut all, mut peek) = (Vec::new(), Peek::default());
        while held() && all.len() < RATE * 180 {
            let from = all.len();
            std::thread::sleep(std::time::Duration::from_millis(30));
            self.read(&mut all)?;
            level(loudness(&all[from..]));
            peek.look(&all, so_far);
        }
        Ok(all)
    }

    /// The next thing anyone says, as text, once they pause. After a breath
    /// `whole` may say that nothing has to follow. None: `on` said no. `so_far`: see `Peek`.
    pub fn next(
        &mut self,
        on: &dyn Fn() -> bool,
        level: &mut dyn FnMut(f32),
        text: &mut dyn FnMut(&[f32]) -> Result<String, String>,
        whole: &dyn Fn(&str) -> bool,
        so_far: &mut dyn FnMut(&[f32]) -> bool,
    ) -> Result<Option<String>, String> {
        let (mut all, mut judged, mut ear) = (Vec::new(), 0, Ear::new());
        let mut peek = Peek::default();
        // What was said up to this breath; only silence has come since.
        let mut before: Option<String> = None;
        while on() {
            let from = all.len();
            std::thread::sleep(std::time::Duration::from_millis(30));
            self.read(&mut all)?;
            level(loudness(&all[from..]));
            while all.len() >= judged + PIECE {
                let now = loudness(&all[judged..judged + PIECE]);
                judged += PIECE;
                let done = ear.hear(now);
                if ear.quiet == 0 {
                    before = None;
                }
                if done || (ear.loud >= Ear::TALKING && ear.quiet == Ear::BREATH) {
                    let said = match before.take() {
                        Some(said) => said,
                        None => text(&all)?,
                    };
                    // "... and then open Excel and": more comes, after a longer thought.
                    let more = unfinished(&said) && ear.quiet < Ear::PAUSE * 3 && ear.pieces < Ear::LONGEST;
                    if (done && !more) || whole(&said) {
                        return Ok(Some(said));
                    }
                    before = Some(said);
                }
            }
            if ear.loud >= Ear::TALKING && ear.quiet == 0 {
                peek.look(&all, so_far);
            }
            // Nobody talks: keep only the last half second, for the first word.
            if ear.loud == 0 && judged > RATE / 2 {
                all.drain(..judged - RATE / 2);
                judged = RATE / 2;
            }
        }
        Ok(None)
    }
}

/// `PLEXAR_TRANSCRIBE_DLL_DIR`, else the folder installed beside the app.
pub fn engine_dir() -> PathBuf {
    std::env::var_os("PLEXAR_TRANSCRIBE_DLL_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            let beside = std::env::current_exe().ok()?.parent()?.to_path_buf();
            // Linux packages have programs in usr/bin and the rest in usr/lib.
            Some(if cfg!(target_os = "linux") {
                beside.with_file_name("lib").join("Plexar Leap/transcribe")
            } else {
                beside.join("transcribe")
            })
        })
        .unwrap_or_default()
}

#[cfg(windows)]
mod win {
    use super::RATE;
    use windows::Win32::Foundation::E_ACCESSDENIED;
    use windows::Win32::Media::Audio::{
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
        AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient,
        IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eCapture, eConsole, eRender,
    };
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_RCONTROL};

    fn down(key: u16) -> bool {
        // SAFETY: a plain query.
        unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
    }

    /// The push-to-talk key, right Ctrl, is held, whatever app is in front.
    pub fn talk_key() -> bool {
        down(VK_RCONTROL.0) || leap_windows::win::monitor::talk_key_held()
    }

    /// Windows and the apps see that key held too: what Leap types would become shortcuts.
    pub fn talk_key_shows() -> bool {
        down(VK_RCONTROL.0)
    }

    /// Another key is down too: a shortcut such as Ctrl+C, not talking.
    pub fn typing() -> bool {
        (0x08..0xFF).any(|k| k != VK_RCONTROL.0 && k != VK_CONTROL.0 && down(k))
    }

    /// The default microphone, as 16 kHz mono; Windows converts.
    pub struct Mic {
        client: IAudioClient,
        capture: IAudioCaptureClient,
    }

    impl Mic {
        pub fn open() -> Result<Self, String> {
            Self::start(false)
        }

        /// What the computer plays, instead of the microphone.
        pub fn computer() -> Result<Self, String> {
            Self::start(true)
        }

        fn start(computer: bool) -> Result<Self, String> {
            let err = |e: windows::core::Error| match e.code() {
                E_ACCESSDENIED => {
                    "Windows blocks the microphone. Allow desktop apps under Settings, Privacy & security, Microphone."
                        .into()
                }
                _ => format!("the sound did not start: {}", e.message()),
            };
            let format = WAVEFORMATEX {
                wFormatTag: 3, // float
                nChannels: 1,
                nSamplesPerSec: RATE as u32,
                nAvgBytesPerSec: RATE as u32 * 4,
                nBlockAlign: 4,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            // SAFETY: COM is started for this thread first; `format` outlives the call.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(err)?;
                let device = all
                    .GetDefaultAudioEndpoint(if computer { eRender } else { eCapture }, eConsole)
                    .map_err(|_| {
                        if computer {
                            "no speakers were found"
                        } else {
                            "no microphone was found"
                        }
                    })?;
                let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(err)?;
                let mut how = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
                if computer {
                    how |= AUDCLNT_STREAMFLAGS_LOOPBACK;
                }
                // A buffer of 3 s (in 100 ns), to lose nothing while text is made.
                client
                    .Initialize(AUDCLNT_SHAREMODE_SHARED, how, 30_000_000, 0, &format, None)
                    .map_err(err)?;
                let capture: IAudioCaptureClient = client.GetService().map_err(err)?;
                client.Start().map_err(err)?;
                Ok(Mic { client, capture })
            }
        }

        /// Add what came in since the last call.
        pub fn read(&mut self, to: &mut Vec<f32>) -> Result<(), String> {
            let err = |e: windows::core::Error| format!("the microphone stopped: {}", e.message());
            // SAFETY: Windows owns `data` until ReleaseBuffer: `n` mono floats.
            unsafe {
                while self.capture.GetNextPacketSize().map_err(err)? > 0 {
                    let (mut data, mut n, mut flags) = (std::ptr::null_mut(), 0, 0);
                    self.capture
                        .GetBuffer(&mut data, &mut n, &mut flags, None, None)
                        .map_err(err)?;
                    if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                        to.resize(to.len() + n as usize, 0.0);
                    } else {
                        to.extend_from_slice(std::slice::from_raw_parts(data.cast::<f32>(), n as usize));
                    }
                    self.capture.ReleaseBuffer(n).map_err(err)?;
                }
            }
            Ok(())
        }
    }

    impl Drop for Mic {
        fn drop(&mut self) {
            // SAFETY: our own stream. Stopped so the microphone light goes out.
            let _ = unsafe { self.client.Stop() };
        }
    }
}

#[cfg(any(windows, target_os = "linux"))]
mod engine {
    use std::ffi::{CStr, CString, c_char, c_void};

    use super::{Path, RATE};

    #[cfg(target_os = "linux")]
    use library::linux::{FILE, Library, find, open};
    #[cfg(windows)]
    use library::windows::{FILE, Library, find, open};

    mod library {
        #[cfg(windows)]
        pub mod windows {
            use std::ffi::CStr;
            use std::path::Path;

            use windows::Win32::Foundation::{FARPROC, HMODULE};
            use windows::Win32::System::LibraryLoader::{
                GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
            };
            use windows::core::{HSTRING, PCSTR};

            pub const FILE: &str = "transcribe.dll";
            pub type Library = HMODULE;

            /// SAFETY: runs the library's own start-up code.
            pub unsafe fn open(file: &Path) -> Result<Library, String> {
                // SAFETY: the caller's.
                unsafe { LoadLibraryExW(&HSTRING::from(file), None, LOAD_WITH_ALTERED_SEARCH_PATH) }
                    .map_err(|e| e.message())
            }

            /// SAFETY: `lib` is loaded.
            pub unsafe fn find(lib: Library, name: &CStr) -> FARPROC {
                // SAFETY: the caller's.
                unsafe { GetProcAddress(lib, PCSTR(name.as_ptr().cast())) }
            }
        }

        #[cfg(target_os = "linux")]
        pub mod linux {
            use std::ffi::{CStr, CString, c_char, c_int, c_void};
            use std::path::Path;
            use std::ptr::NonNull;

            // In the C library every Rust program here is linked with.
            unsafe extern "C" {
                fn dlopen(file: *const c_char, how: c_int) -> *mut c_void;
                fn dlsym(lib: *mut c_void, name: *const c_char) -> *mut c_void;
                fn dlerror() -> *const c_char;
            }
            const RTLD_NOW: c_int = 2;

            pub const FILE: &str = "libtranscribe.so";
            pub type Library = NonNull<c_void>;

            /// SAFETY: runs the library's own start-up code.
            pub unsafe fn open(file: &Path) -> Result<Library, String> {
                let file = CString::new(file.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
                // SAFETY: a NUL-terminated path; `dlerror` is set after a failure.
                unsafe {
                    NonNull::new(dlopen(file.as_ptr(), RTLD_NOW)).ok_or_else(|| match dlerror() {
                        e if e.is_null() => "no reason given".into(),
                        e => CStr::from_ptr(e).to_string_lossy().into_owned(),
                    })
                }
            }

            /// SAFETY: `lib` is loaded.
            pub unsafe fn find(lib: Library, name: &CStr) -> Option<NonNull<c_void>> {
                // SAFETY: the caller's.
                NonNull::new(unsafe { dlsym(lib.as_ptr(), name.as_ptr()) })
            }
        }
    }

    type Handle = *mut c_void;

    // Struct ids and field offsets of the 0.6 binding (`load` checks sizes).
    const LOAD: i32 = 0;
    const SESSION: i32 = 1;
    const RUN: i32 = 2;
    const RUN_LANGUAGE: usize = 32;

    fn text(p: *const c_char) -> String {
        if p.is_null() {
            return String::new();
        }
        // SAFETY: the library returns NUL-terminated strings it keeps alive.
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }

    /// SAFETY: `F` must be the export's real signature, as a function pointer.
    unsafe fn export<F: Copy>(lib: Library, name: &CStr) -> Result<F, String> {
        // SAFETY: a loaded library and a NUL-terminated name; `F` is a pointer.
        unsafe {
            let f = find(lib, name).ok_or_else(|| format!("the speech engine has no {}", name.to_string_lossy()))?;
            assert_eq!(size_of::<F>(), size_of_val(&f));
            Ok(std::mem::transmute_copy(&f))
        }
    }

    /// The speech engine with its model loaded.
    pub struct Engine {
        model: Handle,
        session: Handle,
        run_params: Vec<u64>,
        status: unsafe extern "C" fn(i32) -> *const c_char,
        run: unsafe extern "C" fn(Handle, *const f32, i32, *const c_void) -> i32,
        full_text: unsafe extern "C" fn(Handle) -> *const c_char,
        session_free: unsafe extern "C" fn(Handle),
        model_free: unsafe extern "C" fn(Handle),
    }

    impl Engine {
        /// Load on a thread with 8 MB of stack: the graphics start-up needs it.
        pub fn load(dir: &Path, model: &Path) -> Result<Self, String> {
            let c = |p: &Path| CString::new(p.to_string_lossy().as_bytes()).map_err(|_| "a bad path".to_string());
            // SAFETY: signatures are those of the 0.6 binding, whose version and
            // struct sizes are checked before any struct is filled. Each params
            // buffer has the size the library asks for and is set by its init.
            unsafe {
                let lib = open(&dir.join(FILE)).map_err(|e| format!("the speech engine did not load: {e}"))?;
                let version: unsafe extern "C" fn() -> *const c_char = export(lib, c"transcribe_version")?;
                let version = text(version());
                if !version.starts_with("0.6.") {
                    return Err(format!("the speech engine is version {version}, Leap needs 0.6"));
                }
                let size: unsafe extern "C" fn(i32) -> usize = export(lib, c"transcribe_abi_struct_size")?;
                let params = |id: i32, init: &CStr| -> Result<Vec<u64>, String> {
                    let init: unsafe extern "C" fn(*mut c_void) = export(lib, init)?;
                    let mut buf = vec![0u64; size(id).div_ceil(8)];
                    init(buf.as_mut_ptr().cast());
                    Ok(buf)
                };
                let status: unsafe extern "C" fn(i32) -> *const c_char = export(lib, c"transcribe_status_string")?;
                let check = |what: &str, st: i32| match st {
                    0 => Ok(()),
                    _ => Err(format!("the speech engine could not {what}: {}", text(status(st)))),
                };
                let backends: unsafe extern "C" fn(*const c_char) -> i32 = export(lib, c"transcribe_init_backends")?;
                check("start", backends(c(dir)?.as_ptr()))?;
                let mut e = Engine {
                    model: std::ptr::null_mut(),
                    session: std::ptr::null_mut(),
                    run_params: params(RUN, c"transcribe_run_params_init")?,
                    status,
                    run: export(lib, c"transcribe_run")?,
                    full_text: export(lib, c"transcribe_full_text")?,
                    session_free: export(lib, c"transcribe_session_free")?,
                    model_free: export(lib, c"transcribe_model_free")?,
                };
                let at = RUN_LANGUAGE / 8;
                *e.run_params.get_mut(at).ok_or("the speech engine does not fit Leap")? = c"en".as_ptr() as u64;
                let load: unsafe extern "C" fn(*const c_char, *const c_void, *mut Handle) -> i32 =
                    export(lib, c"transcribe_model_load_file")?;
                let p = params(LOAD, c"transcribe_model_load_params_init")?;
                check(
                    "load its model",
                    load(c(model)?.as_ptr(), p.as_ptr().cast(), &mut e.model),
                )?;
                let session: unsafe extern "C" fn(Handle, *const c_void, *mut Handle) -> i32 =
                    export(lib, c"transcribe_session_init")?;
                let p = params(SESSION, c"transcribe_session_params_init")?;
                check("open a session", session(e.model, p.as_ptr().cast(), &mut e.session))?;
                // The first run compiles for the graphics card; pay for it now.
                // Longer speech is a second program there.
                for secs in [3, 12] {
                    let _ = e.text(&vec![0.0; RATE * secs]);
                }
                Ok(e)
            }
        }

        /// The language of the next sound, such as `c"ja"`; None: the engine finds out by itself.
        pub fn language(&mut self, code: Option<&'static CStr>) {
            self.run_params[RUN_LANGUAGE / 8] = code.map_or(0, |c| c.as_ptr() as u64);
        }

        pub fn text(&mut self, sound: &[f32]) -> Result<String, String> {
            let n = i32::try_from(sound.len()).map_err(|_| "that was too long")?;
            // SAFETY: a live session, `n` samples, params from their init.
            unsafe {
                match (self.run)(self.session, sound.as_ptr(), n, self.run_params.as_ptr().cast()) {
                    0 => Ok(text((self.full_text)(self.session)).trim().to_string()),
                    st => Err(format!("the speech engine failed: {}", text((self.status)(st)))),
                }
            }
        }
    }

    // SAFETY: the handles belong to no thread, and `&mut self` keeps two threads from using them at once.
    unsafe impl Send for Engine {}

    impl Drop for Engine {
        fn drop(&mut self) {
            // SAFETY: handles from the library, freed once, the session first.
            unsafe {
                if !self.session.is_null() {
                    (self.session_free)(self.session);
                }
                if !self.model.is_null() {
                    (self.model_free)(self.model);
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::io::Read;
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc::{Receiver, TryRecvError, channel};

    use super::RATE;
    pub use crate::linux::{talk_key, typing};

    /// The default microphone, as 16 kHz mono, from the desktop's own recorder.
    pub struct Mic {
        recorder: Child,
        sound: Receiver<Vec<f32>>,
    }

    impl Mic {
        pub fn open() -> Result<Self, String> {
            Self::start(false)
        }

        /// What the computer plays, instead of the microphone.
        pub fn computer() -> Result<Self, String> {
            Self::start(true)
        }

        fn start(computer: bool) -> Result<Self, String> {
            let rate = RATE.to_string();
            // PulseAudio (PipeWire answers to it too), PipeWire, ALSA.
            let tools: [(&str, &[&str]); 3] = [
                (
                    "parec",
                    &[
                        "--raw",
                        "--format=float32le",
                        "--channels=1",
                        "--latency-msec=30",
                        "--rate",
                        &rate,
                    ],
                ),
                ("pw-record", &["--format=f32", "--channels=1", "--rate", &rate, "-"]),
                (
                    "arecord",
                    &["-q", "-t", "raw", "-f", "FLOAT_LE", "-c", "1", "-r", &rate],
                ),
            ];
            // Only parec knows the sound of the computer by a fixed name.
            let tools = if computer { &tools[..1] } else { &tools[..] };
            let mut recorder = (tools.iter())
                .find_map(|(tool, args)| {
                    let mut cmd = Command::new(tool);
                    if computer {
                        cmd.args(["-d", "@DEFAULT_MONITOR@"]);
                    }
                    cmd.args(*args)
                        .stdin(Stdio::null())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null());
                    cmd.spawn().ok()
                })
                .ok_or("the microphone needs parec, from the package pulseaudio-utils")?;
            let mut out = recorder.stdout.take().ok_or("the recorder has no output")?;
            let (tx, sound) = channel();
            std::thread::spawn(move || {
                let (mut buf, mut have) = ([0u8; 4096], 0);
                while let Ok(n) = out.read(&mut buf[have..]) {
                    if n == 0 {
                        return;
                    }
                    have += n;
                    let whole = have / 4 * 4;
                    let samples = buf[..whole].as_chunks::<4>().0.iter();
                    let samples = samples.map(|b| f32::from_le_bytes(*b));
                    if tx.send(samples.collect()).is_err() {
                        return;
                    }
                    buf.copy_within(whole..have, 0);
                    have -= whole;
                }
            });
            Ok(Mic { recorder, sound })
        }

        /// Add what came in since the last call.
        pub fn read(&mut self, to: &mut Vec<f32>) -> Result<(), String> {
            loop {
                match self.sound.try_recv() {
                    Ok(part) => to.extend(part),
                    Err(TryRecvError::Empty) => return Ok(()),
                    Err(TryRecvError::Disconnected) => return Err("the microphone stopped, or there is none".into()),
                }
            }
        }
    }

    impl Drop for Mic {
        fn drop(&mut self) {
            let _ = self.recorder.kill();
            let _ = self.recorder.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feed (loudness, pieces) steps; after how many pieces it was done.
    fn ear(steps: &[(f32, u32)]) -> Option<usize> {
        let mut e = Ear::new();
        let all = steps.iter().flat_map(|(level, n)| (0..*n).map(move |_| *level));
        all.enumerate().find_map(|(i, level)| e.hear(level).then_some(i + 1))
    }

    #[test]
    fn it_sends_after_a_pause_and_not_before() {
        let talk = 0.05;
        assert_eq!(ear(&[(0.001, 50), (talk, 60), (0.001, 100)]), Some(155));
        // Talking from the first moment, and a short breath in between.
        assert_eq!(ear(&[(talk, 50), (0.001, 30), (talk, 50), (0.001, 60)]), Some(175));
        // A quiet microphone, and a noisy room.
        assert!(ear(&[(0.0002, 50), (0.004, 60), (0.0002, 100)]).is_some());
        assert!(ear(&[(0.02, 300), (0.15, 60), (0.02, 100)]).is_some());
        // Silence, and a mouse click.
        assert_eq!(ear(&[(0.001, 5000)]), None);
        assert_eq!(ear(&[(0.001, 50), (0.2, 3), (0.001, 1000)]), None);
        // Someone who never pauses.
        let on_and_on = [(0.1, 20), (0.01, 5)].repeat(400);
        assert_eq!(ear(&on_and_on), Some(9000));
    }

    #[test]
    fn the_name_begins_and_ends_a_conversation() {
        use Heard::*;
        for (said, asleep, awake) in [
            ("Leap.", Wake(None), Sleep),
            ("Hey Leap!", Wake(None), Sleep),
            ("Leap, open Chrome.", Wake(Some("open Chrome.")), Task("open Chrome.")),
            (
                "Plexar Leap open Chrome",
                Wake(Some("open Chrome")),
                Task("open Chrome"),
            ),
            ("Open Chrome.", Nothing, Task("Open Chrome.")),
            ("Hey, open Chrome.", Nothing, Task("Hey, open Chrome.")),
            ("Stop listening.", Nothing, Sleep),
            ("Leap, go to sleep.", Nothing, Sleep),
            ("Leap, stop.", Nothing, Nothing),
            ("Turn off the lights", Nothing, Task("Turn off the lights")),
            ("Thank you.", Nothing, Nothing),
            ("Leap on", Wake(None), Nothing),
            ("Leap off", Nothing, Sleep),
            (
                "Log error: it typed in the wrong box.",
                Nothing,
                Report("it typed in the wrong box."),
            ),
            ("Leap, log error.", Report(""), Report("")),
            ("Log errors to a file", Nothing, Task("Log errors to a file")),
            ("", Nothing, Nothing),
        ] {
            assert_eq!(converse(said, false), asleep, "{said}");
            assert_eq!(converse(said, true), awake, "{said}");
        }
        assert!(whole("Leap", false) && whole("open Chrome", true) && whole("stop", true));
        assert!(!whole("open Chrome", false) && !whole("write to Sam", true) && !whole("log error", true));
        assert_eq!(request("Leap, open Chrome."), Some("open Chrome."));
        assert_eq!(request("Hey, open Chrome."), Some("Hey, open Chrome."));
        assert_eq!(request(" ... "), None);
        assert!(is_stop("Stop.") && is_stop("Leap, stop!") && is_stop("stop it now"));
        for said in [
            "Thanks.",
            "Thank you.",
            "Okay, great, thank you so much!",
            "Leap, thanks",
            "Thanks, Leap.",
            "That\u{2019}s all, thanks",
            "That's all.",
        ] {
            assert!(is_thanks(said), "{said}");
        }
        for said in [
            "",
            "Okay.",
            "Got it",
            "Thank Sam for the cake",
            "Write thanks a lot to Ann",
            "Thanks, now open Chrome",
            "Is that all?",
        ] {
            assert!(!is_thanks(said), "{said}");
        }
        assert!(!is_stop("Stop the music in Spotify") && !is_stop("open Chrome"));
    }

    /// `LEAP_VOICE_MODEL=x.gguf LEAP_VOICE_WAVS=dir PLEXAR_TRANSCRIBE_DLL_DIR=dir
    /// cargo test -p plexar-leap voice -- --ignored --nocapture`
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    #[ignore = "needs the speech engine, its model and sound files"]
    fn it_hears_words() {
        let run = || {
            let var = |k: &str| PathBuf::from(std::env::var_os(k).unwrap_or_else(|| panic!("set {k}")));
            let t = std::time::Instant::now();
            let mut e = Engine::load(&engine_dir(), &var("LEAP_VOICE_MODEL")).unwrap();
            println!("loaded in {} ms", t.elapsed().as_millis());
            // LEAP_VOICE_ANY=1: other languages than English too.
            if std::env::var_os("LEAP_VOICE_ANY").is_some() {
                e.language(None);
            }
            let mut files: Vec<_> = std::fs::read_dir(var("LEAP_VOICE_WAVS")).unwrap().flatten().collect();
            files.retain(|f| f.path().extension().is_some_and(|x| x == "wav"));
            for _ in 0..2 {
                for f in &files {
                    let raw = std::fs::read(f.path()).unwrap();
                    let sound: Vec<f32> = (raw[44..].as_chunks::<2>().0.iter())
                        .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0)
                        .collect();
                    let t = std::time::Instant::now();
                    let said = e.text(&sound).unwrap();
                    let secs = sound.len() as f32 / RATE as f32;
                    println!("{:4} ms for {secs:.1} s: {said}", t.elapsed().as_millis());
                }
            }
        };
        std::thread::Builder::new()
            .stack_size(8 << 20)
            .spawn(run)
            .unwrap()
            .join()
            .unwrap();
    }

    /// Opens the microphone for half a second; the sound is thrown away.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    #[ignore = "opens the microphone"]
    fn the_microphone_gives_sound() {
        let mut mic = Mic::open().unwrap();
        let mut all = Vec::new();
        for _ in 0..50 {
            std::thread::sleep(std::time::Duration::from_millis(10));
            mic.read(&mut all).unwrap();
        }
        println!("{} samples, loudness {:.5}", all.len(), loudness(&all));
        assert!(all.len() > RATE / 4);
    }
}
