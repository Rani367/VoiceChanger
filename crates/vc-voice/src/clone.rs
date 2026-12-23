//! A new voice from a recording of 5 to 30 seconds: whether it can be used, which part of it is best, and what
//! each engine needs to know.

use crate::{
    Result, Voice, VoiceError, VoiceInfo,
    chatterbox::{self, Ear, Files, Normal, PROMPT, Role, SHARP, TOKEN, resample},
    runtime::Graph,
    rvc::spec::{LATENT, WARM},
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use vc_dsp::{Block, clean::Denoiser};

/// Least speech, in seconds. The user reads "5" everywhere; short pauses between words do not count here.
const LEAST: f32 = 4.0;
/// Longest pause that stays, in tokens of 40 ms. The networks look at ten seconds, and silence teaches nothing.
const PAUSE: usize = 8;
/// Speech is brought to this level in dBFS, the one the networks were trained at.
const LEVEL: f32 = -23.0;
/// Where the noise is less than this far below the speech, in dB, it is removed first. The file engine copies the
/// noise of a clip into the voice: 20 dB below cost 0.8 of 5 points of naturalness.
const CLEAN: f32 = 30.0;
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
        if self.speech_level < -75.0 {
            Some("There is no speech in this recording. Check that the right microphone is on.".into())
        } else if self.speech_level < -50.0 {
            Some("The recording is too quiet. Move closer to the microphone and record it again.".into())
        } else if self.speech < LEAST {
            Some(format!("This recording has only {:.1} s of speech. At least 5 seconds are needed, and 10 to 30 work best.", self.speech))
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
    // A mean of powers, so the short pauses inside the speech hardly count.
    let spoken: Vec<f32> = loud.iter().zip(&speech).filter(|(_, s)| **s).map(|(p, _)| *p).collect();
    let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len().max(1) as f32;
    let speech_level = decibels(mean(if spoken.is_empty() { &loud } else { &spoken }));
    loud.sort_by(f32::total_cmp);
    let noise_level = decibels(mean(&loud[..loud.len().div_ceil(10)]));
    let seconds = |tokens: usize| (tokens * TOKEN) as f32 / 16000.0;
    let findings = Findings { seconds: seconds(level.len()), speech: seconds(speech.iter().filter(|s| **s).count()), speech_level, noise_level, clipped: 0.0 };
    (findings, speech)
}

/// The same suppressor as in the live graph, at 48 kHz. Keeps length and start.
fn remove_noise(x: &mut Vec<f32>) {
    const BLOCK: usize = 480;
    let mut denoiser = Denoiser::new();
    denoiser.prepare(BLOCK);
    let (len, late) = (x.len(), denoiser.latency());
    x.resize(len + late, 0.0);
    x.chunks_mut(BLOCK).for_each(|c| denoiser.process(c));
    x.drain(..late);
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
        let audio: Vec<f32> = audio.iter().map(|v| crate::sane(*v, chatterbox::LARGEST)).collect();
        let x16 = resample(&audio, rate, 16000, SHARP);
        let (mut findings, speech) = listen(&x16);
        findings.clipped = clipped(&audio);
        if let Some(why) = findings.problem() {
            return Err(VoiceError::Recording(why));
        }
        let mut x48 = resample(&audio, rate, 48000, SHARP);
        let peak = x48.iter().fold(1e-9f32, |m, v| m.max(v.abs()));
        let gain = 10f32.powf((LEVEL - findings.speech_level) / 20.0).min(0.95 / peak);
        x48.iter_mut().for_each(|v| *v *= gain);
        if findings.speech_level - findings.noise_level < CLEAN {
            remove_noise(&mut x48);
        }
        let x24 = without_pauses(&resample(&x48, 48000, 24000, SHARP), &speech);
        Ok(Self { findings, x16: resample(&x24, 24000, 16000, SHARP), x24 })
    }

    /// Speech without long pauses.
    pub fn seconds(&self) -> f32 {
        self.x24.len() as f32 / 24000.0
    }

    /// Where the ten seconds start that sound most like the whole, in samples at 16 kHz. Fails if there seem to be
    /// two people.
    pub fn best(&self, ear: &mut Ear) -> Result<usize> {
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
        Ok(best.1)
    }

    /// Up to ten seconds from there, at 16 and at 24 kHz.
    pub fn piece(&self, from: usize) -> [&[f32]; 2] {
        let to = self.x16.len().min(from + PROMPT * TOKEN);
        [&self.x16[from..to], &self.x24[from / 2 * 3..self.x24.len().min(to / 2 * 3)]]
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

// ---- the live engine's half -----------------------------------------------------------------------

/// Frames of 10 ms that one step converts, and that the stored speech of two people has, one after the other.
pub const PIECE: usize = 100;
pub const SPOKEN: usize = 1200;
const STEPS: usize = 50;
/// The search ends after this time even if it has made fewer steps.
const PATIENCE: Duration = Duration::from_secs(60);
/// Largest size of the vector, in standard deviations of the library's vectors. Larger ones ruin the sound.
const SIZE: f32 = 1.0;
const SPEED: f32 = 0.2;

/// How close a live voice came to its clip: the cosines of two speaker encoders, before and after the search.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Closeness {
    pub before: [f32; 2],
    pub after: [f32; 2],
    pub steps: usize,
}

/// Searches the vector of the live engine that makes other people sound like the clip.
///
/// The live engine only knows voices that lie between those of its 108 speakers, so the result leans towards the
/// person but is not that person. It starts from a guess that was learned from the library. Then each step converts
/// one second of stored speech and follows the slope of its likeness to the clip.
pub fn live_vector(files: &Files, clip: &[f32], timbre: &[f32], pitch: f32, progress: impl FnMut(f32) -> Result<()>) -> Result<(Arc<[f32]>, Closeness)> {
    search(files, clip, timbre, pitch, STEPS, progress)
}

fn search(files: &Files, clip: &[f32], timbre: &[f32], pitch: f32, steps: usize, mut progress: impl FnMut(f32) -> Result<()>) -> Result<(Arc<[f32]>, Closeness)> {
    let (voice, mut u) = {
        let mut ear = files.graph(Role::SecondEar)?;
        ear.input(0).iter_mut().zip(clip.iter().cycle()).for_each(|(a, b)| *a = *b);
        ear.input(1).copy_from_slice(timbre);
        ear.run()?;
        (ear.output(0).to_vec(), ear.output(1).to_vec())
    };
    let mut speech = files.graph(Role::Speech)?;
    speech.input(0)[0] = pitch.clamp(50.0, 500.0);
    speech.run()?;
    let mut fit = files.graph(Role::Fit)?;
    fit.input(3).copy_from_slice(timbre);
    fit.input(4).copy_from_slice(&voice);

    let mut random = Normal::new(1);
    let mut step = |fit: &mut Graph, u: &[f32], i: usize| {
        // A random piece of one person's speech, the two taking turns.
        let room = SPOKEN / 2 - WARM - PIECE;
        let start = i % 2 * SPOKEN / 2 + (random.uniform() * room as f64) as usize;
        let rows = start * LATENT..(start + WARM + PIECE) * LATENT;
        let latent = fit.input(1).iter_mut().zip(&speech.output(0)[rows.clone()]).zip(&speech.output(1)[rows]);
        latent.for_each(|((x, mean), spread)| *x = mean + spread * random.next().unwrap_or_default());
        excite(&speech.output(2)[start + WARM..][..PIECE], &mut random, fit.input(2));
        fit.input(0).copy_from_slice(u);
        fit.run()?;
        let (alike, slope) = (fit.output(0), fit.output(1));
        if !slope.iter().chain(alike).all(|v| v.is_finite()) {
            return Err(VoiceError::Internal("the search for a live voice left the numbers".into()));
        }
        Ok([alike[0], alike[1]])
    };
    let mut closeness = Closeness { before: [0.0; 2], after: [0.0; 2], steps: 0 };
    let started = Instant::now();
    // Adam: running means of the slope and of its square.
    let (mut mean, mut square) = (vec![0.0f32; u.len()], vec![0.0f32; u.len()]);
    loop {
        let done = (closeness.steps as f32 / steps as f32).max(started.elapsed().as_secs_f32() / PATIENCE.as_secs_f32()).min(1.0);
        progress(done)?;
        let alike = step(&mut fit, &u, closeness.steps)?;
        let first = if closeness.steps == 0 { &mut closeness.before } else { &mut closeness.after };
        // One piece says little, so the result is a mean over about ten.
        let share = if closeness.steps <= 1 { 1.0 } else { 0.1 };
        first.iter_mut().zip(alike).for_each(|(a, b)| *a += (b - *a) * share);
        if done >= 1.0 {
            return Ok((fit.output(2).into(), closeness));
        }
        closeness.steps += 1;
        let (k, speed) = (closeness.steps as i32, SPEED * 0.5 * (1.0 + (std::f32::consts::PI * done).cos()));
        for (((u, slope), m), s) in u.iter_mut().zip(fit.output(1)).zip(&mut mean).zip(&mut square) {
            *m = 0.9 * *m + 0.1 * slope;
            *s = 0.99 * *s + 0.01 * slope * slope;
            *u += speed * (*m / (1.0 - 0.9f32.powi(k))) / ((*s / (1.0 - 0.99f32.powi(k))).sqrt() + 1e-8);
        }
        let size = (dot(&u, &u) / u.len() as f32).sqrt();
        u.iter_mut().for_each(|u| *u *= (SIZE / size).min(1.0));
    }
}

/// The excitation of the live engine's decoder for frames of 10 ms: a sine at the pitch, or noise where that is 0.
fn excite(hz: &[f32], random: &mut Normal, out: &mut [f32]) {
    let mut phase = 0.0f64;
    for (hz, out) in hz.iter().zip(out.as_chunks_mut::<480>().0) {
        for y in out {
            phase = (phase + *hz as f64 / 48000.0).fract();
            let noise = random.next().unwrap_or_default();
            *y = if *hz > 0.0 { 0.1 * (phase * std::f64::consts::TAU).sin() as f32 + 0.003 * noise } else { noise * 0.1 / 3.0 };
        }
    }
}

impl Files {
    /// A new voice for both engines, the work behind [`crate::Studio::clone_voice`]. Takes about a minute, nearly all
    /// of it for the live half. `info.pitch` should already say how high the person speaks.
    pub fn clone_voice(&self, audio: &[f32], rate: u32, info: VoiceInfo, mut progress: impl FnMut(f32) -> Result<()>) -> Result<Voice> {
        progress(0.0)?;
        let sample = Sample::new(audio, rate)?;
        let mut ear = self.ear()?;
        let [clip, x24] = sample.piece(sample.best(&mut ear)?);
        let voice = ear.voice(x24, 24000)?;
        drop(ear);
        let (vector, _) = live_vector(self, clip, &voice.timbre, info.pitch.median, |p| progress(0.05 + 0.95 * p))?;
        Ok(Voice { info, data: voice.join(vector) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        chatterbox::FileVoice,
        runtime::{Places, Runtime},
    };
    use std::path::PathBuf;

    /// A recording of a volunteer. They stay on the developer's computer, so elsewhere the tests that need one pass.
    fn recording(name: &str) -> Option<(Vec<f32>, u32)> {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/sources").join(name).with_extension("wav");
        let Ok(mut r) = hound::WavReader::open(&path) else {
            println!("SKIPPED: no {}", path.display());
            return None;
        };
        Some((r.samples::<i16>().map(|s| s.unwrap() as f32 / 32768.0).collect(), r.spec().sample_rate))
    }
    fn files() -> Option<Files> {
        let places = Places::of_project().ok()?;
        if !places.models.join(chatterbox::FOLDER).join("weights.bin").exists() {
            println!("SKIPPED: no models in {}", places.models.display());
            return None;
        }
        Some(Files::open(Runtime::open(places, || {}).unwrap()).unwrap())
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
            let Some((x, rate)) = recording(name) else { return };
            let s = Sample::new(&x, rate).unwrap();
            println!("{:12.12} {:?}, {:.1} s left", name, s.findings, s.seconds());
            assert!(s.seconds() > 6.0 && s.findings.speech_level - s.findings.noise_level > 18.0 && s.findings.clipped < 1e-4);
            let level = listen(&s.x16).0.speech_level;
            assert!((level - LEVEL).abs() < 3.0, "{level}");
        }
    }

    #[test]
    fn unusable_recordings_say_why() {
        let Some((x, rate)) = recording("Antoni") else { return };
        let with = |f: &dyn Fn(usize, f32) -> f32| x.iter().enumerate().map(|(i, v)| f(i, *v)).collect::<Vec<_>>();
        let noise = hiss(x.len(), -30.0);
        for (what, x, word) in [
            ("nothing", vec![], "no speech"),
            ("silence", vec![0.0; 240_000], "no speech"),
            ("only noise", hiss(240_000, -40.0), "noise"),
            ("three seconds", x[..72_000].to_vec(), "only 2."),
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
    fn noise_is_removed_before_it_becomes_part_of_the_voice() {
        let Some((x, rate)) = recording("Antoni") else { return };
        let noise = hiss(x.len(), -42.0);
        let noisy: Vec<f32> = x.iter().zip(&noise).map(|(a, b)| a + b).collect();
        let (clean, dirty) = (Sample::new(&x, rate).unwrap(), Sample::new(&noisy, rate).unwrap());
        // Noise in what is left, measured in the pauses.
        let below = |s: &Sample| listen(&s.x16).0.speech_level - listen(&s.x16).0.noise_level;
        println!("noise lies {:.0} dB below the speech in the recording, {:.0} dB in the sample, {:.0} dB without added noise", dirty.findings.speech_level - dirty.findings.noise_level, below(&dirty), below(&clean));
        assert!(below(&dirty) > 35.0 && (dirty.seconds() - clean.seconds()).abs() < 0.5);
    }

    #[test]
    fn long_pauses_are_shortened() {
        let Some((x, rate)) = recording("Antoni") else { return };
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
        let (Some(files), Some((a, rate)), Some((b, _))) = (files(), recording("Antoni"), recording("Blake")) else { return };
        let mut ear = files.ear().unwrap();
        let mut voice = |x: &[f32]| {
            let s = Sample::new(x, rate)?;
            let from = s.best(&mut ear)?;
            ear.voice(s.piece(from)[1], 24000)
        };
        let alone = voice(&a).unwrap();
        // Ten bad seconds first: the same speech through a bad telephone, with noise.
        let mut last = 0.0;
        let bad = a.iter().zip(hiss(a.len(), -45.0)).map(|(v, n)| {
            last += 0.12 * (v - last);
            3.0 * last + n
        });
        let mixed: Vec<f32> = bad.chain(a.iter().copied()).chain(a.iter().copied()).collect();
        let chosen = voice(&mixed).unwrap();
        let alike = dot(&unit(alone.timbre.to_vec()), &unit(chosen.timbre.to_vec()));
        println!("timbre of the chosen part against the good recording: {alike:.3}");
        assert!(alike > 0.9);
        let two: Vec<f32> = a.iter().chain(&b).copied().collect();
        match voice(&two) {
            Err(VoiceError::Recording(why)) => assert!(why.contains("two different voices")),
            other => panic!("{:?}", other.map(|v| v.timbre)),
        }
    }

    #[test]
    fn a_clone_works_in_both_engines_and_is_closer_than_the_guess() {
        let (Some(files), Some((x, rate))) = (files(), recording("Darius")) else { return };
        let sample = Sample::new(&x, rate).unwrap();
        let mut ear = files.ear().unwrap();
        let from = sample.best(&mut ear).unwrap();
        let [clip, x24] = sample.piece(from);
        let voice = ear.voice(x24, 24000).unwrap();
        // Ten steps are enough to see that the search goes the right way.
        let mut steps = 0;
        let count = |_| {
            steps += 1;
            Ok(())
        };
        let started = Instant::now();
        let (vector, near) = search(&files, clip, &voice.timbre, 73.0, 10, count).unwrap();
        println!("{near:.2?} in {steps} reports");
        assert!(near.after[0] + near.after[1] > near.before[0] + near.before[1]);
        // A computer that is busy with other tests runs out of time before, as it should.
        assert!(near.steps == 10 || (near.steps > 1 && started.elapsed() >= PATIENCE), "{near:?}");
        let info = crate::Studio::voices(&crate::mock::MockStudio::default())[0].info.clone();
        let data = voice.join(vector);
        assert_eq!((data.engine.as_str(), data.vectors[0].len()), (crate::rvc::ENGINE, crate::rvc::spec::VOICE));
        assert_eq!(FileVoice::of(&Voice { info, data }).unwrap(), voice);
        let stop = search(&files, clip, &voice.timbre, 73.0, 10, |p| if p > 0.2 { Err(VoiceError::Cancelled) } else { Ok(()) });
        assert!(matches!(stop, Err(VoiceError::Cancelled)));
    }
}
