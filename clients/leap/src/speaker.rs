//! Leap's own voice: Kokoro-82M (Apache 2.0), run on the processor by ONNX Runtime.
//! What it says never leaves this computer.

use std::path::{Path, PathBuf};

use loqui_g2p::{Dialect, G2p, OovFallback};
use ort::session::Session;
use ort::value::Tensor;

use crate::voice;

const FROM: &str =
    "https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/1939ad2a8e416c0acfeecc08a694d14ef25f2231";
const MODEL_SHA: &str = "8fbea51ea711f2af382e88c833d9e288c6dc82ce5e98421ea61c058ce21a34cb";
const MODEL_SIZE: u64 = 325_532_232;
const VOICE_SIZE: u64 = 522_240;
/// Samples a second in what it says.
pub const RATE: u32 = 24_000;
/// The most signs the model takes at once.
const MOST: usize = 510;
/// Longer sentences are cut, so the first words come soon.
const LONG: usize = 200;

/// Every English voice: its name in the model, and its checksum. The first letters are the accent (british, american)
/// and male or female.
pub const VOICES: &[(&str, &str)] = &[
    (
        "bm_daniel",
        "6b3194bbceffb746733cbc22c8f593dd44e401a71d53895a2dca891bc595a1e8",
    ),
    (
        "bm_fable",
        "f889083196807b4adb15e9204252165f503b8d33d3982e681c52443c49d798f1",
    ),
    (
        "bm_george",
        "c4b235a4c1f2cd3b939fed08b899ce9385638b763f7b73a59616c4fc9bd6c9bc",
    ),
    (
        "bm_lewis",
        "b8f671cef828c30e66fdf0b0756a76bba58f6bb3398cbbf27058642acbcedb97",
    ),
    (
        "bf_alice",
        "08afa6ba24da61ea5e8efa139e5aadc938d83f0a6da5a900adaf763ac1da5573",
    ),
    (
        "bf_emma",
        "669fe0647f9dd04fcab92f1439a40eeb4c8b4ab1f82e4996fe3d918ce4a63b73",
    ),
    (
        "bf_isabella",
        "3754352c4aaa46d17f27654ab7518d65b62ad6163a0f55a5f4330c2da2c4e94f",
    ),
    (
        "bf_lily",
        "5e0ee32ebe64a467124976b14e69590746f1c4ce41a12b587a50c862edfea335",
    ),
    (
        "am_adam",
        "162b035ed91cfc48b6046982184c645f72edcdd1b82843347f605d7bf7b15716",
    ),
    (
        "am_echo",
        "3968b92c3c4cd1c4416dbded36c13eaa388a90d5788d02a13e4d781f5f8cf3c3",
    ),
    (
        "am_eric",
        "e8b5be17edd1e3636901ce7598baafe2dc8dd8ff707a0c23bf9e461add7e2832",
    ),
    (
        "am_fenrir",
        "c27989f741f7ee34d273a39d8a595cc0837d35f5ced9a29b7cc162614616df43",
    ),
    (
        "am_liam",
        "52403be32fd047c6a44517cb0bcd6b134f2a18baa73e70ef41651e0eab921ade",
    ),
    (
        "am_michael",
        "1d1f21dd8da39c30705cd4c75d039d265e9bc4a2a93ed09bc9e1b1225eb95ba1",
    ),
    (
        "am_onyx",
        "da5d135b424164916d75a68ffb4c2abce3d7d5ccc82dd1ee6cf447ce286145e6",
    ),
    (
        "am_puck",
        "fcf73c989033e9233e0b98713eca600c8c74dcc1614b37009d5450ff4a2274a0",
    ),
    (
        "am_santa",
        "61150cf726ab6c5ed7a99f90a304f91f5a72c00c592e89ec94e5df11c319227a",
    ),
    (
        "af_alloy",
        "c4a6b876047fd7fb472edf4ebd63cfac7c3b958a7cae7c106e8f038ca6308c45",
    ),
    (
        "af_aoede",
        "4a004c33430762e2461eedb2013fad808ef4ab3121f5300f554476caf58d8361",
    ),
    (
        "af_bella",
        "f69d836209b78eb8c66e75e3cda491e26ea838a3674257e9d4e5703cbaf55c8b",
    ),
    (
        "af_heart",
        "d583ccff3cdca2f7fae535cb998ac07e9fcb90f09737b9a41fa2734ec44a8f0b",
    ),
    (
        "af_jessica",
        "a240a5e3c15b43563d6e923bdca8ef5613a23471d9b77653694012435df23bd8",
    ),
    (
        "af_kore",
        "9be5221b6a941c04b561959b8ff0b06e809444dcc4ab7e75a7b23606f691819e",
    ),
    (
        "af_nicole",
        "cd2191ab31b914ed7b318416b0e4440fdf392ddad9106a060819aa600a64f59a",
    ),
    (
        "af_nova",
        "18778272caa0d0eebaea251c35fd635f038434f9eee5e691d02a174bd328414f",
    ),
    (
        "af_river",
        "00a2bcf82b1d86e8f19902ede58c65ccf6c0e43b44b7d74fad54e5d8933c9c30",
    ),
    (
        "af_sarah",
        "4409fbc125afabacc615d94db5398d847006a737b0247d6892b7a9a0007a2f0a",
    ),
    (
        "af_sky",
        "4435255c9744f3f31659e0d714ab7689bf65d9e77ec1cce060f083912614f0b9",
    ),
];

fn folder() -> Option<PathBuf> {
    Some(voice::model_path()?.with_file_name("kokoro"))
}

fn files() -> impl Iterator<Item = (String, String, &'static str, u64)> {
    let model = ("model.onnx".into(), "onnx/model.onnx".into(), MODEL_SHA, MODEL_SIZE);
    let voices = VOICES.iter().map(|(id, sha)| {
        let name = format!("{id}.bin");
        (name.clone(), format!("voices/{name}"), *sha, VOICE_SIZE)
    });
    std::iter::once(model).chain(voices)
}

/// Get the model and all voices, what is not here yet. `progress` gets the percentage.
pub fn download(progress: &mut dyn FnMut(u64)) -> Result<(), String> {
    let dir = folder().ok_or("no home folder")?;
    let all: u64 = files().map(|f| f.3).sum();
    let mut before = 0;
    for (name, path, sha, size) in files() {
        let to = dir.join(name);
        if !to.is_file() {
            voice::fetch(&format!("{FROM}/{path}"), sha, size, &to, &mut |got| {
                progress((before + got) * 100 / all);
                true
            })?;
        }
        before += size;
    }
    Ok(())
}

/// ONNX Runtime, installed beside the speech engine.
fn runtime() -> PathBuf {
    let lib = if cfg!(windows) {
        "onnxruntime.dll"
    } else {
        "libonnxruntime.so"
    };
    voice::engine_dir().with_file_name("onnx").join(lib)
}

/// The number of each sign in Kokoro's alphabet, from its tokenizer.json.
fn number(sign: char) -> Option<i64> {
    SIGNS.iter().find(|s| s.0 == sign).map(|s| s.1)
}

const SIGNS: &[(char, i64)] = &[
    ('$', 0),
    (';', 1),
    (':', 2),
    (',', 3),
    ('.', 4),
    ('!', 5),
    ('?', 6),
    ('\u{2014}', 9),
    ('\u{2026}', 10),
    ('"', 11),
    ('(', 12),
    (')', 13),
    ('\u{201c}', 14),
    ('\u{201d}', 15),
    (' ', 16),
    ('\u{303}', 17),
    ('\u{2a3}', 18),
    ('\u{2a5}', 19),
    ('\u{2a6}', 20),
    ('\u{2a8}', 21),
    ('\u{1d5d}', 22),
    ('\u{ab67}', 23),
    ('A', 24),
    ('I', 25),
    ('O', 31),
    ('Q', 33),
    ('S', 35),
    ('T', 36),
    ('W', 39),
    ('Y', 41),
    ('\u{1d4a}', 42),
    ('a', 43),
    ('b', 44),
    ('c', 45),
    ('d', 46),
    ('e', 47),
    ('f', 48),
    ('h', 50),
    ('i', 51),
    ('j', 52),
    ('k', 53),
    ('l', 54),
    ('m', 55),
    ('n', 56),
    ('o', 57),
    ('p', 58),
    ('q', 59),
    ('r', 60),
    ('s', 61),
    ('t', 62),
    ('u', 63),
    ('v', 64),
    ('w', 65),
    ('x', 66),
    ('y', 67),
    ('z', 68),
    ('\u{251}', 69),
    ('\u{250}', 70),
    ('\u{252}', 71),
    ('\u{e6}', 72),
    ('\u{3b2}', 75),
    ('\u{254}', 76),
    ('\u{255}', 77),
    ('\u{e7}', 78),
    ('\u{256}', 80),
    ('\u{f0}', 81),
    ('\u{2a4}', 82),
    ('\u{259}', 83),
    ('\u{25a}', 85),
    ('\u{25b}', 86),
    ('\u{25c}', 87),
    ('\u{25f}', 90),
    ('\u{261}', 92),
    ('\u{265}', 99),
    ('\u{268}', 101),
    ('\u{26a}', 102),
    ('\u{29d}', 103),
    ('\u{26f}', 110),
    ('\u{270}', 111),
    ('\u{14b}', 112),
    ('\u{273}', 113),
    ('\u{272}', 114),
    ('\u{274}', 115),
    ('\u{f8}', 116),
    ('\u{278}', 118),
    ('\u{3b8}', 119),
    ('\u{153}', 120),
    ('\u{279}', 123),
    ('\u{27e}', 125),
    ('\u{27b}', 126),
    ('\u{281}', 128),
    ('\u{27d}', 129),
    ('\u{282}', 130),
    ('\u{283}', 131),
    ('\u{288}', 132),
    ('\u{2a7}', 133),
    ('\u{28a}', 135),
    ('\u{28b}', 136),
    ('\u{28c}', 138),
    ('\u{263}', 139),
    ('\u{264}', 140),
    ('\u{3c7}', 142),
    ('\u{28e}', 143),
    ('\u{292}', 147),
    ('\u{294}', 148),
    ('\u{2c8}', 156),
    ('\u{2cc}', 157),
    ('\u{2d0}', 158),
    ('\u{2b0}', 162),
    ('\u{2b2}', 164),
    ('\u{2193}', 169),
    ('\u{2192}', 171),
    ('\u{2197}', 172),
    ('\u{2198}', 173),
    ('\u{1d7b}', 177),
];

pub struct Speaker {
    model: Session,
    british: G2p,
    american: G2p,
}

impl Speaker {
    pub fn load() -> Result<Speaker, String> {
        Self::from(&runtime(), &folder().ok_or("no home folder")?.join("model.onnx"))
    }

    fn from(runtime: &Path, model: &Path) -> Result<Speaker, String> {
        let err = |e: &dyn std::fmt::Display| format!("Leap's voice did not start: {e}");
        let env = ort::init_from(runtime)
            .map_err(|e| err(&e))?
            .build()
            .map_err(|e| err(&e))?;
        let cores = std::thread::available_parallelism().map_or(4, usize::from);
        let model = Session::builder(&env)
            .map_err(|e| err(&e))?
            .with_intra_threads((cores / 2).clamp(2, 8))
            .map_err(|e| err(&e))?
            .commit_from_file(model)
            .map_err(|e| err(&e))?;
        let words = |d| G2p::new(d, OovFallback::Neural).map_err(|e| err(&e));
        Ok(Speaker {
            model,
            british: words(Dialect::British)?,
            american: words(Dialect::American)?,
        })
    }

    /// One part of an answer, as sound.
    pub fn say(&mut self, voice: &str, text: &str) -> Result<Vec<f32>, String> {
        let err = |e: &dyn std::fmt::Display| format!("Leap could not speak: {e}");
        let (id, _) = (VOICES.iter().find(|v| v.0 == voice)).ok_or("no such voice")?;
        let style = std::fs::read(folder().ok_or("no home folder")?.join(format!("{id}.bin"))).map_err(|e| err(&e))?;
        let words = if id.starts_with('b') {
            &self.british
        } else {
            &self.american
        };
        let mut signs: Vec<i64> = words.phonemize(&spoken(text)).chars().filter_map(number).collect();
        signs.truncate(MOST);
        if signs.is_empty() {
            return Ok(Vec::new());
        }
        // One row of 256 numbers for each length.
        let row = style
            .as_chunks::<1024>()
            .0
            .get(signs.len())
            .ok_or("the voice file is damaged")?;
        let row: Vec<f32> = row.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        signs.insert(0, 0);
        signs.push(0);
        let ids = Tensor::from_array(([1, signs.len()], signs)).map_err(|e| err(&e))?;
        let style = Tensor::from_array(([1usize, 256], row)).map_err(|e| err(&e))?;
        let speed = Tensor::from_array(([1usize], vec![1.0f32])).map_err(|e| err(&e))?;
        let out = (self.model)
            .run(ort::inputs!["input_ids" => ids, "style" => style, "speed" => speed])
            .map_err(|e| err(&e))?;
        let (_, sound) = out[0].try_extract_tensor::<f32>().map_err(|e| err(&e))?;
        Ok(sound.to_vec())
    }
}

/// An answer in parts to say one after the other: sentences, and long ones cut at a comma or a space.
pub fn parts(text: &str) -> Vec<String> {
    let mut all = Vec::new();
    for line in text.lines() {
        let mut from = 0;
        let ends = line.char_indices().filter(|(i, c)| {
            // "3.5" and "U.S. page" are not the end of a sentence.
            let mut next = line[i + c.len_utf8()..].chars();
            let last = line[from.min(*i)..*i].rsplit(' ').next().unwrap_or("");
            matches!(c, '.' | '!' | '?')
                && next.next() == Some(' ')
                && next.next().is_some_and(|n| !n.is_lowercase())
                && !(*c == '.' && (last.contains('.') || last.chars().count() < 3))
        });
        let ends: Vec<usize> = ends.map(|(i, _)| i + 1).chain([line.len()]).collect();
        for end in ends {
            let mut rest = line[from..end].trim();
            from = end;
            while let Some((most, _)) = rest.char_indices().nth(LONG) {
                let cut = rest[..most].rfind([',', ';', ':']).filter(|c| *c > LONG / 3);
                let cut = cut.or_else(|| rest[..most].rfind(' ')).map_or(most, |c| c + 1);
                all.push(rest[..cut].trim().to_string());
                rest = rest[cut..].trim();
            }
            all.push(rest.to_string());
        }
    }
    all.retain(|p| p.chars().any(char::is_alphanumeric));
    all
}

/// Words that are written one way and said another: 2026-10-06, https://plexar.tech/leap.
fn spoken(text: &str) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let date = |w: &str| {
        let (day, after) = w.split_at_checked(10)?;
        let mut n = day.split('-').map(|p| p.parse::<usize>().ok());
        let (y, m, d) = (n.next()??, n.next()??, n.next()??);
        let month = MONTHS.get(m.checked_sub(1)?)?;
        (!after.starts_with(char::is_alphanumeric)).then(|| format!("{month} {d}, {y}{after}"))
    };
    let site = |w: &str| {
        let rest = w.strip_prefix("https://").or_else(|| w.strip_prefix("http://"))?;
        Some(rest.split('/').next()?.trim_start_matches("www.").replace('.', " dot "))
    };
    let words = text
        .split(' ')
        .map(|w| date(w).or_else(|| site(w)).unwrap_or_else(|| w.into()));
    words
        .collect::<Vec<_>>()
        .join(" ")
        .replace(" cm", " centimeters")
        .replace(['*', '`', '#'], "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_cut_where_a_person_breathes() {
        assert_eq!(
            parts("QQQ is at $680.84, up 3.5% today. The U.S. market is closed. Is that all? Yes\n\n- one\n..."),
            [
                "QQQ is at $680.84, up 3.5% today.",
                "The U.S. market is closed.",
                "Is that all?",
                "Yes",
                "- one"
            ]
        );
        let long = "word, ".repeat(100) + &"\u{e9}".repeat(450);
        let all = parts(&long);
        assert!(all.iter().all(|p| p.chars().count() <= LONG + 1), "{all:?}");
        assert_eq!(all.concat().replace(' ', "").chars().count(), 500 + 450);
        assert!(parts("").is_empty());
    }

    #[test]
    fn dates_and_sites_are_said_as_words() {
        assert_eq!(
            spoken(
                "It was 762.86 on 2026-10-06. See https://www.plexar.tech/leap 2026-13-06 \u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}"
            ),
            "It was 762.86 on October 6, 2026. See plexar dot tech 2026-13-06 \u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}"
        );
    }

    /// `PLEXAR_TRANSCRIBE_DLL_DIR=clients/app/transcribe LEAP_SAY=dir cargo test --release -p plexar-leap samples --
    /// --ignored --nocapture`: gets the voices, and writes each one's sample to `dir`.
    #[test]
    #[ignore = "downloads 340 MB"]
    fn samples() {
        let dir = PathBuf::from(std::env::var_os("LEAP_SAY").expect("set LEAP_SAY"));
        download(&mut |_| {}).unwrap();
        let mut s = Speaker::load().unwrap();
        for (id, _) in VOICES {
            let name = id[3..4].to_uppercase() + &id[4..];
            let t = std::time::Instant::now();
            let sound = s
                .say(id, &format!("Hello, I'm {name}. What can I do for you?"))
                .unwrap();
            let seconds = sound.len() as f32 / RATE as f32;
            println!("{id}: {seconds:.1} s in {} ms", t.elapsed().as_millis());
            assert!((1.5..8.0).contains(&seconds) && voice::loudness(&sound) > 0.01, "{id}");
            let raw: Vec<u8> = sound.iter().flat_map(|s| s.to_le_bytes()).collect();
            std::fs::write(dir.join(format!("{id}.f32")), raw).unwrap();
        }
    }
}
