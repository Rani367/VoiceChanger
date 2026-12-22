//! Building blocks of the character effects. Each is a small `serde` struct that says what it does, and a
//! processor built from it. `Fx` is the list a preset is written in.

pub mod drive;
pub mod filter;
pub mod modulation;
pub mod parts;
pub mod pitch;
pub mod psola;
pub mod resample;
pub mod reverb;
pub mod ring;
pub mod texture;
pub mod vocoder;
pub mod whisper;

use crate::Block;
use serde::{Deserialize, Serialize};

/// A processor that can be turned up from nothing.
pub trait Effect: Block {
    /// 0 changes nothing but time, 1 is what the preset says. May be called for every few samples while moving.
    fn set_amount(&mut self, amount: f32);
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Fx {
    Shift(psola::Shift),
    Band(filter::Band),
    Tone(filter::Tone),
    Murk(filter::Murk),
    Squash(drive::Squash),
    Drive(drive::Drive),
    Growl(drive::Growl),
    Ring(ring::Ring),
    Slide(ring::Slide),
    Vocoder(vocoder::Vocoder),
    Whisper(whisper::Whisper),
    Chorus(modulation::Chorus),
    Wobble(modulation::Wobble),
    Comb(modulation::Comb),
    Echoes(reverb::Echoes),
    Reverb(reverb::Reverb),
    Codec(texture::Codec),
    Static(texture::Static),
    Bubbles(texture::Bubbles),
}

impl Fx {
    pub fn build(&self) -> Box<dyn Effect> {
        match self {
            Self::Shift(s) => Box::new(psola::Psola::new(*s)),
            Self::Band(s) => Box::new(filter::BandFilter::new(*s)),
            Self::Tone(s) => Box::new(filter::ToneFilter::new(*s)),
            Self::Murk(s) => Box::new(filter::MurkFilter::new(*s)),
            Self::Squash(s) => Box::new(drive::Compressor::new(*s)),
            Self::Drive(s) => Box::new(drive::Saturator::new(*s)),
            Self::Growl(s) => Box::new(drive::Growler::new(*s)),
            Self::Ring(s) => Box::new(ring::RingModulator::new(*s)),
            Self::Slide(s) => Box::new(ring::Slider::new(*s)),
            Self::Vocoder(s) => Box::new(vocoder::VocoderFx::new(s.clone())),
            Self::Whisper(s) => Box::new(whisper::Whisperer::new(*s)),
            Self::Chorus(s) => Box::new(modulation::ChorusFx::new(*s)),
            Self::Wobble(s) => Box::new(modulation::Wobbler::new(*s)),
            Self::Comb(s) => Box::new(modulation::CombFx::new(*s)),
            Self::Echoes(s) => Box::new(reverb::EchoFx::new(s)),
            Self::Reverb(s) => Box::new(reverb::ReverbFx::new(*s)),
            Self::Codec(s) => Box::new(texture::CodecFx::new(*s)),
            Self::Static(s) => Box::new(texture::StaticFx::new(*s)),
            Self::Bubbles(s) => Box::new(texture::BubbleFx::new(*s)),
        }
    }
}

/// Signals with known answers, and the measurements the tests are made of.
#[cfg(test)]
pub mod testing {
    use super::filter::{Shape, Svf, in_series};
    use super::parts::Noise;
    use crate::{Block, RATE};
    use std::f32::consts::TAU;

    pub fn db(audio: &[f32]) -> f32 {
        let power = audio.iter().map(|&x| (x as f64).powi(2)).sum::<f64>() / audio.len() as f64;
        (10.0 * (power + 1e-20).log10()) as f32
    }

    pub fn sine(hz: f32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|i| (std::f64::consts::TAU * hz as f64 * i as f64 / RATE as f64).sin() as f32)
            .collect()
    }

    /// White, at -20 dBFS.
    pub fn noise(len: usize) -> Vec<f32> {
        let mut n = Noise::new(1);
        (0..len).map(|_| 0.173 * n.step()).collect()
    }

    /// Glottal pulses through three resonances, at -20 dBFS. `hz(i)` is the pitch at sample `i`.
    fn voice(len: usize, formants: [f32; 3], hz: impl Fn(usize) -> f32) -> Vec<f32> {
        let mut mouth: Vec<Svf> = [70.0, 90.0, 150.0]
            .iter()
            .zip(formants)
            .map(|(width, f)| Svf::new(Shape::LowPass, f, f / width, 0.0))
            .collect();
        let (mut phase, mut last) = (0.0f64, 0.0);
        let mut audio: Vec<f32> = (0..len)
            .map(|i| {
                phase = (phase + hz(i) as f64 / RATE as f64).fract();
                // Rosenberg's pulse: opens slowly, closes fast, rests.
                let p = phase as f32;
                let flow = if p < 0.4 {
                    0.5 - 0.5 * (TAU * 0.5 * p / 0.4).cos()
                } else if p < 0.56 {
                    (TAU * 0.25 * (p - 0.4) / 0.16).cos()
                } else {
                    0.0
                };
                let push = flow - last;
                last = flow;
                // A series of low-passes gives the natural fall of the spectrum; lift it back a little.
                mouth.iter_mut().fold(push, |x, f| f.step(x))
            })
            .collect();
        let level = 10f32.powf((-20.0 - db(&audio)) / 20.0);
        audio.iter_mut().for_each(|x| *x *= level);
        audio
    }

    pub fn vowel(hz: f32, formants: [f32; 3], len: usize) -> Vec<f32> {
        voice(len, formants, |_| hz)
    }

    /// A vowel that slides from one pitch to another, and its pitch at every sample.
    pub fn glide(from: f32, to: f32, len: usize) -> (Vec<f32>, Vec<f32>) {
        let hz = |i: usize| from * (to / from).powf(i as f32 / len as f32);
        (
            voice(len, [600.0, 1400.0, 2500.0], hz),
            (0..len).map(hz).collect(),
        )
    }

    /// Something with the rhythm of speech: vowels of changing pitch, hiss between them, pauses. -20 dBFS while on.
    pub fn speech(len: usize) -> Vec<f32> {
        let vowels = [
            [700.0, 1200.0, 2600.0],
            [300.0, 2200.0, 3000.0],
            [450.0, 900.0, 2400.0],
            [550.0, 1700.0, 2500.0],
        ];
        let mut hiss = noise(len);
        let mut sharp = Svf::new(Shape::HighPass, 4000.0, 0.7, 0.0);
        hiss.iter_mut().for_each(|x| *x = sharp.step(*x));
        let mut audio = Vec::with_capacity(len + 12_000);
        for i in 0.. {
            if audio.len() >= len {
                break;
            }
            let hz = 115.0 + 12.0 * (i % 5) as f32;
            let vowel = voice(7200, vowels[i % 4], |t| {
                hz * (1.0 + 0.1 * (t as f32 / 1500.0).sin())
            });
            let fade = |t: usize, n: usize| (t.min(n - t) as f32 / 960.0).min(1.0);
            audio.extend(vowel.iter().enumerate().map(|(t, x)| x * fade(t, 7200)));
            let at = audio.len();
            audio.extend((0..3600).map(|t| hiss.get(at + t).unwrap_or(&0.0) * 0.6 * fade(t, 3600)));
            if i % 7 == 6 {
                audio.extend([0.0; 14_400]);
            }
        }
        audio.truncate(len);
        audio
    }

    /// Level of one frequency in dB re full scale RMS (Hann window).
    pub fn level_at(audio: &[f32], hz: f32) -> f32 {
        let (mut re, mut im, mut sum) = (0.0f64, 0.0f64, 0.0f64);
        for (i, &x) in audio.iter().enumerate() {
            let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / audio.len() as f64).cos();
            let t = std::f64::consts::TAU * hz as f64 * i as f64 / RATE as f64;
            re += x as f64 * w * t.cos();
            im += x as f64 * w * t.sin();
            sum += w;
        }
        (10.0 * (2.0 * (re * re + im * im) / (sum * sum) + 1e-20).log10()) as f32
    }

    /// Level in a third of an octave around `hz`.
    pub fn band_level(audio: &[f32], hz: f32) -> f32 {
        let mut f = [Svf::new(Shape::BandPass, hz, 3.0, 0.0); 2];
        let band: Vec<f32> = audio.iter().map(|&x| in_series(&mut f, x)).collect();
        db(&band[4800..])
    }

    /// Centre of the strongest resonance between two frequencies, after lifting the natural 12 dB fall per octave.
    pub fn peak_near(audio: &[f32], from: f32, to: f32) -> f32 {
        let steps: Vec<f32> = (0..=60)
            .map(|i| from * (to / from).powf(i as f32 / 60.0))
            .collect();
        let level = |hz: f32| {
            let mut f = [Svf::new(Shape::BandPass, hz, 7.0, 0.0); 2];
            let band: Vec<f32> = audio.iter().map(|&x| in_series(&mut f, x)).collect();
            db(&band[4800..])
        };
        steps
            .into_iter()
            .map(|hz| (hz, level(hz) + 40.0 * hz.log10()))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap()
            .0
    }

    /// The signal without `hz` and its overtones: what should not be there.
    pub fn without_harmonics(audio: &[f32], hz: f32) -> Vec<f32> {
        // The pitch is never exactly the wanted one, so follow it with the period that explains most.
        let period = RATE / hz;
        let rest = |p: f32| -> Vec<f32> {
            let mut d = super::parts::Delay::new(p as usize + 4);
            audio
                .iter()
                .map(|&x| {
                    let old = d.read(p - 1.0);
                    d.push(x);
                    (x - old) * 0.5f32.sqrt()
                })
                .skip(4800)
                .collect()
        };
        (-20..=20)
            .map(|i| rest(period * (1.0 + i as f32 * 0.0005)))
            .min_by(|a, b| db(a).total_cmp(&db(b)))
            .unwrap()
    }

    /// Gain of a processor at one frequency, in dB, at speech level.
    pub fn response(block: &mut dyn Block, hz: f32) -> f32 {
        let mut audio = sine(hz, 48_000);
        audio.iter_mut().for_each(|x| *x *= 0.1);
        let before = db(&audio);
        block.process(&mut audio);
        db(&audio[24_000..]) - before
    }
}
