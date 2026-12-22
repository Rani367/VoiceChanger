//! A new voice from a recording of 5 to 30 seconds: whether it can be used, which part of it is best, and what
//! each engine needs to know.

use crate::{
    Result, VoiceError,
    chatterbox::{self, Ear, FileVoice, Files, PROMPT, SHARP, TOKEN, resample},
};

/// Least speech, in seconds. The user reads "5" everywhere; short pauses between words do not count here.
const LEAST: f32 = 4.0;
/// Longest pause that stays, in tokens of 40 ms. The networks look at ten seconds, and silence teaches nothing.
const PAUSE: usize = 8;
/// Speech is brought to this level in dBFS, the one the networks were trained at.
const LEVEL: f32 = -23.0;
/// Pieces of one person were at least 0.71 alike (45 people), those of two people in 89 of 100 cases less than this.
const ONE_PERSON: f32 = 0.55;

/// What can be measured about a recording without a network.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Findings {
    pub seconds: f32,
    /// Seconds with speech, short pauses between words included.
    pub speech: f32,
    /// In dBFS.
    pub speech_level: f32,
    /// Of the quietest tenth.
    pub noise_level: f32,
    /// Share of the samples that lie on a cut-off peak.
    pub clipped: f32,
}

impl Findings {
    /// Why this recording cannot become a voice, and what to do about it.
    pub fn problem(&self) -> Option<String> {
        let whole = |s: f32| s.floor() as u32;
        if self.speech_level < -75.0 {
            Some("There is no speech in this recording. Check that the right microphone is on.".into())
        } else if self.speech_level < -50.0 {
            Some("The recording is too quiet. Move closer to the microphone and record it again.".into())
        } else if self.speech < LEAST {
            Some(format!("There are only {} seconds of speech in this recording. At least 5 are needed, and 10 to 30 work best.", whole(self.speech)))
        } else if self.clipped > 0.001 {
            Some("The recording is distorted because it was too loud. Lower the microphone level and record it again.".into())
        } else if self.speech_level - self.noise_level < 12.0 {
            Some("There is too much background noise. Record it again in a quieter place.".into())
        } else {
            None
        }
    }
}

fn decibels(power: f32) -> f32 {
    10.0 * (power + 1e-12).log10()
}

/// The share of samples in runs of three or more that sit at the loudest value of the recording.
fn clipped(x: &[f32]) -> f32 {
    let limit = 0.999 * x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    let flat = x.chunk_by(|a, b| (a.abs() >= limit) == (b.abs() >= limit) && a.signum() == b.signum()).filter(|run| run.len() >= 3 && run[0].abs() >= limit);
    if limit > 0.0 { flat.map(<[f32]>::len).sum::<usize>() as f32 / x.len() as f32 } else { 0.0 }
}

/// Measures a recording at 16 kHz and says for each token of 40 ms whether it belongs to speech.
fn listen(x: &[f32]) -> (Findings, Vec<bool>) {
    let level = chatterbox::levels(x);
    let speech: Vec<bool> = chatterbox::quiet(&level, &level).iter().map(|q| !q).collect();
    let mut loud: Vec<f32> = level.iter().map(|l| 10f32.powf(*l as f32 / 10.0)).collect();
    // The loud half of the speech. Its pauses say nothing about its level.
    let spoken: Vec<f32> = loud.iter().zip(&speech).filter(|(_, s)| **s).map(|(p, _)| *p).collect();
    let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len().max(1) as f32;
    let speech_level = decibels(mean(if spoken.is_empty() { &loud } else { &spoken }));
    loud.sort_by(f32::total_cmp);
    let noise_level = decibels(mean(&loud[..loud.len().div_ceil(10)]));
    let seconds = |tokens: usize| (tokens * TOKEN) as f32 / 16000.0;
    let findings = Findings { seconds: seconds(level.len()), speech: seconds(speech.iter().filter(|s| **s).count()), speech_level, noise_level, clipped: 0.0 };
    (findings, speech)
}

/// Speech at 24 kHz without long pauses, at the level the networks expect.
#[derive(Clone, Debug)]
pub struct Sample {
    pub findings: Findings,
    x24: Vec<f32>,
    x16: Vec<f32>,
}

impl Sample {
    /// Checks a recording and prepares it. The error is meant for the user.
    pub fn new(audio: &[f32], rate: u32) -> Result<Self> {
        let audio: Vec<f32> = audio.iter().map(|v| if v.is_finite() { *v } else { 0.0 }).collect();
        let x16 = resample(&audio, rate, 16000, SHARP);
        let (mut findings, speech) = listen(&x16);
        findings.clipped = clipped(&audio);
        if let Some(why) = findings.problem() {
            return Err(VoiceError::Recording(why));
        }
        let mut x24 = without_pauses(&resample(&audio, rate, 24000, SHARP), &speech);
        let peak = x24.iter().fold(1e-9f32, |m, v| m.max(v.abs()));
        let gain = 10f32.powf((LEVEL - findings.speech_level) / 20.0).min(0.95 / peak);
        x24.iter_mut().for_each(|v| *v *= gain);
        Ok(Self { findings, x16: resample(&x24, 24000, 16000, SHARP), x24 })
    }

    /// Speech without long pauses.
    pub fn seconds(&self) -> f32 {
        self.x24.len() as f32 / 24000.0
    }
    pub fn at_16k(&self) -> &[f32] {
        &self.x16
    }

    /// The ten seconds that sound most like the whole. Fails if there seem to be two people.
    pub fn voice(&self, ear: &mut Ear) -> Result<FileVoice> {
        let (piece, step) = (PROMPT / 2 * TOKEN, 25 * TOKEN);
        let mut timbre = |x: &[f32]| ear.timbre(x).map(unit);
        // Pieces of five seconds next to each other.
        let pieces: Vec<Vec<f32>> = self.x16.chunks(piece).filter(|c| 2 * c.len() >= piece).map(&mut timbre).collect::<Result<_>>()?;
        let least = pieces.iter().enumerate().flat_map(|(i, a)| pieces[..i].iter().map(move |b| dot(a, b))).fold(1.0, f32::min);
        if least < ONE_PERSON {
            return Err(VoiceError::Recording("There seem to be two different voices in this recording. Use one with a single person.".into()));
        }
        let last = self.x16.len().saturating_sub(PROMPT * TOKEN);
        let mut whole = vec![0.0; chatterbox::TIMBRE];
        pieces.iter().for_each(|p| whole.iter_mut().zip(p).for_each(|(a, b)| *a += b));
        let mut best = (f32::MIN, 0);
        for start in (0..=last).step_by(step) {
            // With ten seconds or less there is nothing to choose.
            let alike = if last < step { 0.0 } else { dot(&timbre(&self.x16[start..][..PROMPT * TOKEN])?, &whole) };
            best = if alike > best.0 { (alike, start) } else { best };
        }
        let from = best.1 / 2 * 3;
        ear.voice(&self.x24[from..self.x24.len().min(from + PROMPT * TOKEN * 3 / 2)], 24000)
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}
fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let length = dot(&v, &v).sqrt().max(1e-9);
    v.iter_mut().for_each(|x| *x /= length);
    v
}

/// Cuts the middle out of pauses longer than [`PAUSE`]. `speech` has one entry per 960 samples.
fn without_pauses(x: &[f32], speech: &[bool]) -> Vec<f32> {
    const N: usize = TOKEN * 3 / 2;
    let mut out: Vec<f32> = Vec::with_capacity(x.len());
    let mut at = 0;
    for run in speech.chunk_by(|a, b| a == b) {
        let end = at + run.len();
        let piece = &x[(at * N).min(x.len())..(end * N).min(x.len())];
        if run[0] || run.len() <= PAUSE {
            out.extend_from_slice(piece);
        } else {
            let half = PAUSE / 2 * N;
            // Nothing before the first and after the last word but half a pause.
            if at > 0 {
                out.extend_from_slice(&piece[..half]);
            }
            if end < speech.len() {
                join(&mut out, &piece[piece.len() - half..]);
            }
        }
        at = end;
    }
    out
}

/// Appends with a blend of 5 ms.
fn join(out: &mut Vec<f32>, x: &[f32]) {
    let n = 120.min(out.len()).min(x.len());
    let start = out.len() - n;
    for (i, (a, b)) in out[start..].iter_mut().zip(x).enumerate() {
        let f = (i as f32 + 0.5) / n as f32;
        *a = *a * (1.0 - f) + b * f;
    }
    out.extend_from_slice(&x[n..]);
}

impl Files {
    /// The file half of a new voice.
    pub fn clone_voice(&self, audio: &[f32], rate: u32) -> Result<FileVoice> {
        Sample::new(audio, rate)?.voice(&mut self.ear()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{Places, Runtime};
    use std::{path::PathBuf, sync::Arc};

    fn recording(name: &str) -> (Vec<f32>, u32) {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/sources").join(name).with_extension("wav");
        let mut r = hound::WavReader::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        (r.samples::<i16>().map(|s| s.unwrap() as f32 / 32768.0).collect(), r.spec().sample_rate)
    }
    /// White noise with a level in dBFS.
    fn hiss(n: usize, db: f32) -> Vec<f32> {
        let mut state = 1u32;
        let mut next = move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as f32 / (1 << 23) as f32 - 1.0
        };
        (0..n).map(|_| next() * 3f32.sqrt() * 10f32.powf(db / 20.0)).collect()
    }
    fn refused(x: &[f32], rate: u32) -> String {
        match Sample::new(x, rate) {
            Err(VoiceError::Recording(why)) => why,
            other => panic!("{:?}", other.map(|s| s.findings)),
        }
    }

    #[test]
    fn real_recordings_pass() {
        for name in ["Andrea", "Antoni", "Blake", "Butter", "Darius", "Erick", "Glenn", "Midlands_Bedfordshire_Dialect", "english_with_german_accent"] {
            let (x, rate) = recording(name);
            let s = Sample::new(&x, rate).unwrap();
            println!("{:12.12} {:?}, {:.1} s left", name, s.findings, s.seconds());
            assert!(s.seconds() > 6.0 && s.findings.speech_level - s.findings.noise_level > 18.0 && s.findings.clipped < 1e-4);
            let level = listen(s.at_16k()).0.speech_level;
            assert!((level - LEVEL).abs() < 3.0, "{level}");
        }
    }

    #[test]
    fn unusable_recordings_say_why() {
        let (x, rate) = recording("Antoni");
        let with = |f: &dyn Fn(usize, f32) -> f32| x.iter().enumerate().map(|(i, v)| f(i, *v)).collect::<Vec<_>>();
        let noise = hiss(x.len(), -30.0);
        for (what, x, word) in [
            ("nothing", vec![], "no speech"),
            ("silence", vec![0.0; 240_000], "no speech"),
            ("only noise", hiss(240_000, -40.0), "noise"),
            ("three seconds", x[..72_000].to_vec(), "only 2 seconds"),
            ("40 dB too quiet", with(&|_, v| v * 0.01), "too quiet"),
            ("30 dB too loud", with(&|_, v| (v * 30.0).clamp(-1.0, 1.0)), "too loud"),
            ("the same, made quieter later", with(&|_, v| (v * 30.0).clamp(-1.0, 1.0) * 0.2), "too loud"),
            ("noise 8 dB below", with(&|i, v| v + noise[i]), "noise"),
        ] {
            let why = refused(&x, rate);
            println!("{what}: {why}");
            assert!(why.contains(word), "{what}: {why}");
        }
        // Broken samples do no harm.
        assert!(Sample::new(&with(&|i, v| if i % 5000 == 0 { f32::NAN } else { v }), rate).is_ok());
    }

    #[test]
    fn long_pauses_are_shortened() {
        let (x, rate) = recording("Antoni");
        let mut long = x[..96_000].to_vec();
        long.extend(hiss(120_000, -70.0));
        long.extend(&x[96_000..]);
        let (a, b) = (Sample::new(&x, rate).unwrap(), Sample::new(&long, rate).unwrap());
        println!("{:.2} s, with five more seconds of pause {:.2} s", a.seconds(), b.seconds());
        assert!((a.seconds() - b.seconds()).abs() < 0.8);
        // No click where a pause was cut: no step is larger than in the original.
        let step = |x: &[f32]| x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(step(&b.x24) <= 1.1 * step(&a.x24));
    }

    #[test]
    fn finds_the_best_part_and_refuses_two_people() {
        let Ok(places) = Places::of_project() else { return };
        if !places.models.join(chatterbox::FOLDER).join("weights.bin").exists() {
            return println!("SKIPPED: no models in {}", places.models.display());
        }
        let files = Arc::new(Files::open(Runtime::open(places, || {}).unwrap()).unwrap());
        let mut ear = files.ear().unwrap();
        let (a, rate) = recording("Antoni");
        let (b, _) = recording("Blake");
        let alone = Sample::new(&a, rate).unwrap().voice(&mut ear).unwrap();
        // Ten bad seconds first: the same speech through a bad telephone, with noise.
        let mut last = 0.0;
        let bad = a.iter().zip(hiss(a.len(), -45.0)).map(|(v, n)| {
            last += 0.12 * (v - last);
            3.0 * last + n
        });
        let mixed: Vec<f32> = bad.chain(a.iter().copied()).chain(a.iter().copied()).collect();
        let chosen = Sample::new(&mixed, rate).unwrap().voice(&mut ear).unwrap();
        let alike = dot(&unit(alone.timbre.to_vec()), &unit(chosen.timbre.to_vec()));
        println!("timbre of the chosen part against the good recording: {alike:.3}");
        assert!(alike > 0.9);
        let two: Vec<f32> = a.iter().chain(&b).copied().collect();
        match Sample::new(&two, rate).unwrap().voice(&mut ear) {
            Err(VoiceError::Recording(why)) => assert!(why.contains("two different voices")),
            other => panic!("{:?}", other.map(|v| v.timbre)),
        }
    }
}
