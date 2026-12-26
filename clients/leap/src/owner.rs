//! Whose voice is it? With "always listen" on, Leap can follow only the person
//! whose voice it learned. The voiceprint, 256 numbers, stays on this computer.
//!
//! Model: WeSpeaker ResNet34 trained on VoxCeleb (CC BY 4.0), run by Windows' own
//! machine learning. On Linux nothing runs it yet. The idea and the threshold are OpenUltron's (Apache 2.0).

use std::f64::consts::PI;
#[cfg(not(windows))]
use std::path::Path;
use std::path::PathBuf;

use crate::voice::{self, RATE};

const URL: &str = "https://huggingface.co/Wespeaker/wespeaker-voxceleb-resnet34-LM/resolve/f0c48c298fd835726c27956a5d617bad7115627e/voxceleb_resnet34_LM.onnx";
const SHA: &str = "7bb2f06e9df17cdf1ef14ee8a15ab08ed28e8d0ef5054ee135741560df2ec068";
const SIZE: u64 = 26_530_309;
/// Said once each to learn a voice.
pub const LINES: [&str; 3] = [
    "Leap, open my email and read me the latest message",
    "Leap, what does this page say about the weather tomorrow",
    "Leap, put the browser on the left and turn the music down",
];
/// The same person scores 0.36 and more, others about 0.1.
const SAME: f32 = 0.3;
/// Less speech than this cannot be judged.
const ENOUGH: f32 = 0.8;
/// More does not make it surer.
const MOST: usize = RATE * 8;
const BANDS: usize = 80;

fn file(name: &str) -> Option<PathBuf> {
    Some(voice::model_path()?.with_file_name(name))
}

/// A voice was learned.
pub fn known() -> bool {
    file("owner.json").is_some_and(|f| f.is_file())
}

pub fn forget() -> Result<(), String> {
    match file("owner.json").map(std::fs::remove_file) {
        Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("could not forget the voice: {e}")),
        _ => Ok(()),
    }
}

/// The part with somebody talking, and how many seconds of it are speech.
fn speech(sound: &[f32]) -> (&[f32], f32) {
    let piece = RATE / 50;
    let loud: Vec<f32> = sound.chunks_exact(piece).map(voice::loudness).collect();
    let top = loud.iter().copied().fold(0.0, f32::max);
    let talks = |l: &f32| top > 0.0 && *l > 0.15 * top;
    let Some(first) = loud.iter().position(talks) else {
        return (&[], 0.0);
    };
    let last = loud.iter().rposition(talks).unwrap_or(first);
    let part = &sound[first * piece..(last + 1) * piece];
    let count = loud.iter().filter(|l| talks(l)).count();
    (&part[..part.len().min(MOST)], count as f32 * 0.02)
}

/// Loudness in 80 bands every 10 ms, computed as the model learned it (Kaldi's log-mel filter banks).
fn bands(sound: &[f32]) -> Vec<f32> {
    const WIDE: usize = 400;
    const STEP: usize = 160;
    const FFT: usize = 512;
    let mel = |f: f64| 1127.0 * (1.0 + f / 700.0).ln();
    let (low, high) = (mel(20.0), mel(RATE as f64 / 2.0));
    let edge = |i: usize| low + (high - low) * i as f64 / (BANDS + 1) as f64;
    let weights: Vec<[f64; FFT / 2]> = (0..BANDS)
        .map(|b| {
            std::array::from_fn(|k| {
                let m = mel((k * RATE) as f64 / FFT as f64);
                let up = (m - edge(b)) / (edge(b + 1) - edge(b));
                let down = (edge(b + 2) - m) / (edge(b + 2) - edge(b + 1));
                up.min(down).max(0.0)
            })
        })
        .collect();
    let wave: Vec<(f64, f64)> = (0..FFT).map(|i| (2.0 * PI * i as f64 / FFT as f64).sin_cos()).collect();
    let window: Vec<f64> = (0..WIDE)
        .map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / (WIDE - 1) as f64).cos()).powf(0.85))
        .collect();
    let mut out: Vec<f64> = Vec::new();
    for frame in sound.windows(WIDE).step_by(STEP) {
        let mean = frame.iter().map(|s| f64::from(*s)).sum::<f64>() / WIDE as f64;
        let x: Vec<f64> = frame.iter().map(|s| (f64::from(*s) - mean) * 32768.0).collect();
        let x: Vec<f64> = (0..WIDE)
            .map(|i| (x[i] - 0.97 * x[i.saturating_sub(1)]) * window[i])
            .collect();
        let power: Vec<f64> = (0..FFT / 2)
            .map(|k| {
                let (mut re, mut im) = (0.0, 0.0);
                for (i, v) in x.iter().enumerate() {
                    let (sin, cos) = wave[k * i % FFT];
                    re += v * cos;
                    im -= v * sin;
                }
                re * re + im * im
            })
            .collect();
        out.extend(weights.iter().map(|w| {
            let sum: f64 = w.iter().zip(&power).map(|(a, b)| a * b).sum();
            sum.max(1.19e-7).ln()
        }));
    }
    let rows = (out.len() / BANDS).max(1) as f64;
    let mean: Vec<f64> = (0..BANDS)
        .map(|b| out.iter().skip(b).step_by(BANDS).sum::<f64>() / rows)
        .collect();
    out.iter()
        .enumerate()
        .map(|(i, v)| (v - mean[i % BANDS]) as f32)
        .collect()
}

fn unit(v: Vec<f32>) -> Vec<f32> {
    let long = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
    v.into_iter().map(|x| x / long).collect()
}

fn alike(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

#[cfg(windows)]
mod win {
    use std::path::Path;

    use windows::AI::MachineLearning::{LearningModel, LearningModelBinding, LearningModelSession, TensorFloat};
    use windows::core::{HSTRING, Interface, h};

    use super::BANDS;

    pub struct Model(LearningModelSession);

    impl Model {
        pub fn load(path: &Path) -> Result<Model, String> {
            let err = |e: windows::core::Error| format!("the voice model did not load: {}", e.message());
            let model = LearningModel::LoadFromFilePath(&HSTRING::from(path)).map_err(err)?;
            LearningModelSession::CreateFromModel(&model).map(Model).map_err(err)
        }

        pub fn run(&self, all: &[f32]) -> Result<Vec<f32>, String> {
            let run = || -> windows::core::Result<Vec<f32>> {
                let shape = [1, (all.len() / BANDS) as i64, BANDS as i64];
                let input = TensorFloat::CreateFromShapeArrayAndDataArray(&shape, all)?;
                let bound = LearningModelBinding::CreateFromSession(&self.0)?;
                bound.Bind(h!("feats"), &input)?;
                let out = self.0.Evaluate(&bound, h!(""))?.Outputs()?.Lookup(h!("embs"))?;
                let out = out.cast::<TensorFloat>()?.GetAsVectorView()?;
                (0..out.Size()?).map(|i| out.GetAt(i)).collect()
            };
            run().map_err(|e| format!("the voice could not be compared: {}", e.message()))
        }
    }
}

#[cfg(windows)]
use win::Model;

#[cfg(not(windows))]
struct Model;

#[cfg(not(windows))]
impl Model {
    fn load(_: &Path) -> Result<Model, String> {
        Err("no program here runs the voice model".into())
    }

    fn run(&self, _: &[f32]) -> Result<Vec<f32>, String> {
        Err("no program here runs the voice model".into())
    }
}

pub struct Voices {
    model: Model,
    owner: Option<Vec<f32>>,
}

impl Voices {
    /// Loads the model, and gets it when it is not here yet.
    pub fn new() -> Result<Voices, String> {
        if !cfg!(windows) {
            return Err("Leap can learn a voice on Windows only for now".into());
        }
        let path = file("speaker.onnx").ok_or("no home folder")?;
        if !path.is_file() {
            voice::fetch(URL, SHA, SIZE, &path, &mut |_| true)?;
        }
        let model = Model::load(&path)?;
        let owner = file("owner.json").and_then(|f| std::fs::read(f).ok());
        let owner = owner.and_then(|b| serde_json::from_slice::<Vec<f32>>(&b).ok());
        Ok(Voices {
            model,
            owner: owner.filter(|o| o.len() == 256),
        })
    }

    fn print(&self, sound: &[f32]) -> Result<Vec<f32>, String> {
        self.model.run(&bands(sound)).map(unit)
    }

    /// Not surely somebody else. Too short to tell: true.
    pub fn is_owner(&self, sound: &[f32]) -> Result<bool, String> {
        let owner = (self.owner.as_ref()).ok_or("Your voice has to be taught again, in Settings")?;
        let (part, seconds) = speech(sound);
        if seconds < ENOUGH {
            return Ok(true);
        }
        Ok(alike(owner, &self.print(part)?) >= SAME)
    }

    /// Learn a voice from a few recordings of one person.
    pub fn learn(&mut self, clips: &[Vec<f32>]) -> Result<(), String> {
        let owner = self.average(clips)?;
        let to = file("owner.json").ok_or("no home folder")?;
        let text = serde_json::to_string(&owner).map_err(|e| e.to_string())?;
        std::fs::write(to, text).map_err(|e| format!("could not keep the voice: {e}"))?;
        self.owner = Some(owner);
        Ok(())
    }

    fn average(&self, clips: &[Vec<f32>]) -> Result<Vec<f32>, String> {
        let mut all = Vec::new();
        for clip in clips {
            let (part, seconds) = speech(clip);
            if seconds < ENOUGH {
                return Err("That was too short. Read the whole sentence".into());
            }
            all.push(self.print(part)?);
        }
        let same = |a: &Vec<f32>| all.iter().all(|b| alike(a, b) >= SAME);
        if all.is_empty() || !all.iter().all(same) {
            return Err("The sentences did not sound like one person. Try again where it is quiet".into());
        }
        Ok(unit(
            (0..all[0].len()).map(|i| all.iter().map(|v| v[i]).sum()).collect(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_lands_in_its_band_and_silence_is_no_speech() {
        let tone = |hz: f64| -> Vec<f32> {
            let at = |i: usize| (2.0 * PI * hz * i as f64 / RATE as f64).sin() as f32;
            // Louder and softer, as the mean of each band is taken out.
            (0..RATE)
                .map(|i| at(i) * if i < RATE / 2 { 0.5 } else { 0.001 })
                .collect()
        };
        let top = |hz| {
            let row: Vec<f32> = bands(&tone(hz))[..BANDS].to_vec();
            (0..BANDS).max_by(|a, b| row[*a].total_cmp(&row[*b])).unwrap()
        };
        assert!(top(300.0) < top(1000.0) && top(1000.0) < top(4000.0));
        assert_eq!(speech(&[0.0; RATE]).1, 0.0);
        assert!((speech(&tone(300.0)).1 - 0.5).abs() < 0.05);
    }

    /// `LEAP_VOICE_WAVS`: 16 kHz files named PERSON-n.wav.
    #[test]
    #[ignore = "needs the model and sound files"]
    fn it_tells_people_apart() {
        let mut v = Voices::new().unwrap();
        let mut all: Vec<(String, Vec<f32>)> = Vec::new();
        let mut clips: Vec<(String, Vec<f32>)> = Vec::new();
        for f in std::fs::read_dir(std::env::var("LEAP_VOICE_WAVS").unwrap())
            .unwrap()
            .flatten()
        {
            let name = f.file_name().to_string_lossy().split('-').next().unwrap().to_string();
            let raw = std::fs::read(f.path()).unwrap();
            let sound: Vec<f32> = (raw[44..].as_chunks::<2>().0.iter())
                .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0)
                .collect();
            let t = std::time::Instant::now();
            all.push((name.clone(), v.print(speech(&sound).0).unwrap()));
            clips.push((name, sound));
            println!("{} in {} ms", f.file_name().to_string_lossy(), t.elapsed().as_millis());
        }
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                let score = alike(&a.1, &b.1);
                println!("{} {} {score:.2}", a.0, b.0);
                assert_eq!(a.0 == b.0, score >= SAME);
            }
        }
        // Not `learn`: that would replace the voice this computer knows.
        let all: Vec<_> = clips.iter().map(|c| c.1.clone()).collect();
        assert!(v.average(&all).is_err(), "two people are not one");
        let first = clips[0].0.clone();
        let one: Vec<_> = clips.iter().filter(|c| c.0 == first).map(|c| c.1.clone()).collect();
        v.owner = Some(v.average(&one).unwrap());
        for (name, sound) in &clips {
            assert_eq!(v.is_owner(sound).unwrap(), *name == first);
        }
        assert!(
            v.is_owner(&clips.last().unwrap().1[..RATE / 2]).unwrap(),
            "too short to tell"
        );
    }
}
