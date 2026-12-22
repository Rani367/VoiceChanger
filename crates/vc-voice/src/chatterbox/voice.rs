//! What the file engine knows about a voice: ten seconds of its speech as tokens and as a mel spectrum, and a
//! vector for its timbre.

use super::{MELS, PROMPT, SECOND_24K, SILENCE, TOKEN};
use crate::{Result, Voice, VoiceData, VoiceError};
use std::sync::Arc;

/// Numbers in a timbre vector.
pub const TIMBRE: usize = 192;

/// Lies behind the live engine's vector in [`VoiceData::vectors`], at the places 1, 2 and 3. So one [`Voice`]
/// serves both engines, and the live engine, which only looks at the first vector, does not notice.
#[derive(Clone, Debug, PartialEq)]
pub struct FileVoice {
    /// [`PROMPT`] whole numbers below 6561, 25 per second. Kept as `f32`, which holds them exactly.
    pub tokens: Arc<[f32]>,
    /// Two rows of [`MELS`] numbers per token.
    pub mel: Arc<[f32]>,
    pub timbre: Arc<[f32]>,
}

impl FileVoice {
    pub fn of(voice: &Voice) -> Result<Self> {
        match voice.data.vectors.get(1..4) {
            Some([tokens, mel, timbre]) => Self::new(tokens.clone(), mel.clone(), timbre.clone()),
            _ => None,
        }
        .ok_or_else(|| VoiceError::Unsupported(format!("{} has no data for files", voice.info.name)))
    }

    fn new(tokens: Arc<[f32]>, mel: Arc<[f32]>, timbre: Arc<[f32]>) -> Option<Self> {
        let sizes = tokens.len() == PROMPT && mel.len() == 2 * PROMPT * MELS && timbre.len() == TIMBRE;
        let finite = mel.iter().chain(&*timbre).all(|v| v.is_finite()) && timbre.iter().any(|v| *v != 0.0);
        let known = tokens.iter().all(|t| (0.0..6561.0).contains(t) && t.fract() == 0.0);
        (sizes && finite && known).then_some(Self { tokens, mel, timbre })
    }

    /// Adds this to the data of a live voice.
    pub fn join(&self, live: Arc<[f32]>) -> VoiceData {
        VoiceData { engine: crate::rvc::ENGINE.into(), vectors: vec![live, self.tokens.clone(), self.mel.clone(), self.timbre.clone()] }
    }

    /// A voice between others. The clip is made of a piece of each, longest first, and the timbres are averaged.
    pub fn blend(parts: &[(FileVoice, f32)]) -> Option<Self> {
        let sum: f32 = parts.iter().map(|p| p.1).sum();
        if parts.is_empty() || !(sum > 0.0 && sum.is_finite()) || parts.iter().any(|p| p.1 < 0.0) {
            return None;
        }
        let mut parts: Vec<_> = parts.iter().map(|(v, w)| (v, w / sum)).collect();
        parts.sort_by(|a, b| b.1.total_cmp(&a.1));
        let (mut tokens, mut mel, mut timbre) = (Vec::new(), Vec::new(), vec![0.0; TIMBRE]);
        let mut share = 0.0;
        for (v, w) in &parts {
            share += w;
            let n = ((share * PROMPT as f32).round() as usize).min(PROMPT) - tokens.len();
            // The piece next to the speech is the end of the last voice, so every piece comes from the start.
            tokens.extend_from_slice(&v.tokens[..n]);
            mel.extend_from_slice(&v.mel[..2 * n * MELS]);
            let length = v.timbre.iter().map(|x| x * x).sum::<f32>().sqrt();
            timbre.iter_mut().zip(&*v.timbre).for_each(|(a, b)| *a += w * b / length);
        }
        Self::new(tokens.into(), mel.into(), timbre.into())
    }
}

/// Repeats a short clip until it fills the ten seconds that the networks expect. Returns the clip at 24 and at 16 kHz.
pub(super) fn ten_seconds(x24: &[f32], x16: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let whole = (x24.len() / (TOKEN * 3 / 2)).min(x16.len() / TOKEN).clamp(1, PROMPT);
    let fill = |x: &[f32], token: usize| x[..(whole * token).min(x.len())].iter().copied().cycle().take(PROMPT * token).collect();
    (fill(x24, TOKEN * 3 / 2), fill(x16, TOKEN))
}

// ---- the library's file ---------------------------------------------------------------------------

/// Voices by the name of their speaker, in a compact file: `VCFV1`, the number of voices, then for each one eight
/// letters of name, the tokens as `u16`, spectrum and timbre as 16-bit floats.
#[derive(Default)]
pub struct Library(Vec<(String, FileVoice)>);

const MAGIC: &[u8] = b"VCFV1";

impl Library {
    pub fn get(&self, speaker: &str) -> Option<&FileVoice> {
        self.0.iter().find(|v| v.0 == speaker).map(|v| &v.1)
    }
    /// The voice of an entry of [`crate::library`], which may be a blend.
    pub fn voice(&self, parts: &[crate::library::Part]) -> Option<FileVoice> {
        match parts {
            [one] => self.get(&one.speaker).cloned(),
            _ => FileVoice::blend(&parts.iter().map(|p| Some((self.get(&p.speaker)?.clone(), p.share))).collect::<Option<Vec<_>>>()?),
        }
    }
    pub fn speakers(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|v| v.0.as_str())
    }

    pub fn write(voices: &[(String, FileVoice)]) -> Vec<u8> {
        let mut out = [MAGIC, &(voices.len() as u16).to_le_bytes()].concat();
        for (name, v) in voices {
            out.extend(name.bytes().chain(std::iter::repeat(b' ')).take(8));
            out.extend(v.tokens.iter().flat_map(|t| (*t as u16).to_le_bytes()));
            out.extend(v.mel.iter().chain(&*v.timbre).flat_map(|x| half::f16::from_f32(*x).to_le_bytes()));
        }
        out
    }

    pub fn read(file: &[u8]) -> Option<Self> {
        let rest = file.strip_prefix(MAGIC)?;
        let (count, mut rest) = rest.split_first_chunk::<2>()?;
        let mut voices = Vec::new();
        for _ in 0..u16::from_le_bytes(*count) {
            let mut take = |n: usize| {
                let (a, b) = rest.split_at_checked(n)?;
                rest = b;
                Some(a)
            };
            let name = std::str::from_utf8(take(8)?).ok()?.trim_end().to_owned();
            let tokens = take(2 * PROMPT)?.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b) as f32).collect();
            let mut floats = |n: usize| Some(take(2 * n)?.as_chunks::<2>().0.iter().map(|b| half::f16::from_le_bytes(*b).to_f32()).collect());
            voices.push((name, FileVoice::new(tokens, floats(2 * PROMPT * MELS)?, floats(TIMBRE)?)?));
        }
        rest.is_empty().then_some(Self(voices))
    }
}

const _: () = assert!(SECOND_24K == 25 * TOKEN * 3 / 2 && (SILENCE as usize) < 6561);
