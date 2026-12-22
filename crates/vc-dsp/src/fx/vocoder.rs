//! Band vocoder: a machine tone wearing the spectrum of the voice.

use super::Effect;
use super::parts::{Follower, Noise, Smooth};
use crate::{Block, RATE};
use serde::{Deserialize, Serialize};
use std::f32::consts::PI;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Vocoder {
    /// Notes of the machine, in Hz. Two that are almost the same beat slowly against each other.
    pub notes_hz: Vec<f32>,
    /// Hiss in the tone, 0..1. Consonants always use hiss.
    pub breath: f32,
    pub mix: f32,
}

const BANDS: usize = 32;
/// Band-passes in a row. Fewer let a loud formant spill into its quiet neighbours, and vowels blur.
const SECTIONS: usize = 4;
type Lanes = [f32; BANDS];

/// One band-pass per lane, written so that the compiler can run many lanes at once.
#[derive(Clone)]
struct Bank {
    a: [Lanes; 3],
    k: Lanes,
    s: [Lanes; 2],
}

impl Bank {
    fn new(centres: &Lanes, q: &Lanes) -> Self {
        let mut bank = Self {
            a: [[0.0; BANDS]; 3],
            k: [0.0; BANDS],
            s: [[0.0; BANDS]; 2],
        };
        for b in 0..BANDS {
            let g = (PI * centres[b] / RATE).tan();
            let k = 1.0 / q[b];
            let a1 = 1.0 / (1.0 + g * (g + k));
            (bank.a[0][b], bank.a[1][b], bank.a[2][b], bank.k[b]) = (a1, g * a1, g * g * a1, k);
        }
        bank
    }
    fn step(&mut self, x: &mut Lanes) {
        for b in 0..BANDS {
            let v3 = x[b] - self.s[1][b];
            let v1 = self.a[0][b] * self.s[0][b] + self.a[1][b] * v3;
            let v2 = self.s[1][b] + self.a[1][b] * self.s[0][b] + self.a[2][b] * v3;
            self.s[0][b] = 2.0 * v1 - self.s[0][b];
            self.s[1][b] = 2.0 * v2 - self.s[1][b];
            x[b] = self.k[b] * v1;
        }
    }
}

/// A row of band-limited pulses: the same power in every harmonic, so every band has something to shape.
#[derive(Clone, Copy)]
struct Pulses {
    phase: f32,
    step: f32,
    last: f32,
}

impl Pulses {
    fn step(&mut self) -> f32 {
        self.phase += self.step;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        // A sawtooth with its corner rounded over two samples (PolyBLEP), then the change from sample to sample.
        let (t, dt) = (self.phase, self.step);
        let corner = if t < dt {
            let t = t / dt;
            2.0 * t - t * t - 1.0
        } else if t > 1.0 - dt {
            let t = (t - 1.0) / dt;
            t * t + 2.0 * t + 1.0
        } else {
            0.0
        };
        let saw = 2.0 * t - 1.0 - corner;
        let pulse = self.last - saw;
        self.last = saw;
        // Unit power whatever the note.
        pulse * 0.5 / self.step.sqrt()
    }
}

pub struct VocoderFx {
    set: Vocoder,
    mix: Smooth,
    listen: [Bank; SECTIONS],
    speak: [Bank; SECTIONS],
    level: Lanes,
    /// Share of hiss per band in voiced speech.
    airy: Lanes,
    /// Makes narrow bands as loud as wide ones.
    even: Lanes,
    pulses: Vec<Pulses>,
    noise: Noise,
    /// Loudness below 1 kHz and above 3.5 kHz: which one wins tells vowels from consonants.
    low: (f32, Follower),
    high: (f32, Follower),
}

impl VocoderFx {
    pub fn new(set: Vocoder) -> Self {
        // Bands as wide as those of the ear, from 110 Hz to 10 kHz.
        let place = |hz: f32| 21.4 * (1.0 + 0.00437 * hz).log10();
        let (from, to) = (place(110.0), place(10_000.0));
        let step = (to - from) / (BANDS - 1) as f32;
        let centres: Lanes =
            std::array::from_fn(|b| (10f32.powf((from + step * b as f32) / 21.4) - 1.0) / 0.00437);
        let widths = centres.map(|hz| step * 24.7 * (1.0 + 0.00437 * hz));
        // Equal sections in a row are narrower than one alone.
        let narrower = ((1.0 / SECTIONS as f32).exp2() - 1.0).sqrt();
        let q = std::array::from_fn(|b| narrower * centres[b] / widths[b]);
        let bank = Bank::new(&centres, &q);
        Self {
            mix: Smooth::new(set.mix, 5.0),
            listen: std::array::from_fn(|_| bank.clone()),
            speak: std::array::from_fn(|_| bank.clone()),
            level: [0.0; BANDS],
            airy: centres
                .map(|hz| (set.breath + 0.5 * ((hz - 3000.0) / 5000.0).clamp(0.0, 1.0)).min(1.0)),
            even: widths
                .map(|w| (RATE / (2.0 * w)).sqrt() / (set.notes_hz.len().max(1) as f32).sqrt()),
            pulses: set
                .notes_hz
                .iter()
                .enumerate()
                .map(|(i, hz)| Pulses {
                    phase: 0.37 * i as f32 % 1.0,
                    step: hz / RATE,
                    last: 0.0,
                })
                .collect(),
            noise: Noise::new(51),
            low: (0.0, Follower::new(2.0, 12.0)),
            high: (0.0, Follower::new(2.0, 12.0)),
            set,
        }
    }
}

impl Effect for VocoderFx {
    fn set_amount(&mut self, amount: f32) {
        self.mix.set(self.set.mix * amount);
    }
}

impl Block for VocoderFx {
    fn process(&mut self, audio: &mut [f32]) {
        let (up, down) = (super::parts::pull(2.0), super::parts::pull(9.0));
        let (below, above) = (
            super::parts::pull(1000.0 / (std::f32::consts::TAU * 1000.0)),
            super::parts::pull(0.0455),
        );
        for x in audio {
            self.low.0 += (*x - self.low.0) * below;
            self.high.0 += (*x - self.high.0) * above;
            let low = self.low.1.step(self.low.0.abs());
            let high = self.high.1.step((*x - self.high.0).abs());
            let hiss = ((high - 0.6 * low) / (0.6 * low + 1e-6)).clamp(0.0, 1.0);

            let mut bands = [*x; BANDS];
            self.listen.iter_mut().for_each(|f| f.step(&mut bands));
            for b in 0..BANDS {
                let level = bands[b].abs();
                self.level[b] +=
                    (level - self.level[b]) * if level > self.level[b] { up } else { down };
            }

            let tone: f32 = self.pulses.iter_mut().map(Pulses::step).sum();
            let noise = 1.7 * self.noise.step() * (self.pulses.len().max(1) as f32).sqrt();
            let mut out: Lanes = std::array::from_fn(|b| {
                let air = self.airy[b].max(hiss);
                tone * (1.0 - air) + noise * air
            });
            self.speak.iter_mut().for_each(|f| f.step(&mut out));
            let mut lanes = [0.0; 8];
            for (b, out) in out.iter().enumerate() {
                lanes[b % 8] += out * self.level[b] * self.even[b];
            }
            *x += (lanes.iter().sum::<f32>() - *x) * self.mix.step();
        }
    }
    fn reset(&mut self) {
        for bank in self.listen.iter_mut().chain(&mut self.speak) {
            bank.s = [[0.0; BANDS]; 2];
        }
        self.level = [0.0; BANDS];
        self.low = (0.0, Follower::new(2.0, 12.0));
        self.high = self.low;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::pitch::Pitch;
    use crate::fx::testing::{db, glide, level_at, noise, sine};

    fn machine() -> VocoderFx {
        VocoderFx::new(Vocoder {
            notes_hz: vec![110.0],
            breath: 0.0,
            mix: 1.0,
        })
    }

    #[test]
    fn sings_its_own_note_whatever_is_said() {
        let mut audio = glide(140.0, 230.0, 96_000).0;
        machine().process(&mut audio);
        let mut pitch = Pitch::new(60.0);
        let (mut right, mut seen) = (0, 0);
        for (i, x) in audio.into_iter().enumerate() {
            if pitch.push(x) && i > 9600 {
                seen += 1;
                right += pitch.hz().is_some_and(|h| (h / 110.0 - 1.0).abs() < 0.01) as usize;
            }
        }
        assert!(right * 10 > seen * 9, "{right} of {seen}");
    }

    #[test]
    fn each_band_follows_the_voice() {
        // A tone in one place must come out in that place only, about as loud as it went in.
        let mut audio = sine(1760.0, 96_000);
        machine().process(&mut audio);
        let at = |hz| level_at(&audio[24_000..], hz);
        assert!(
            at(1760.0) > at(880.0) + 25.0,
            "{} {}",
            at(1760.0),
            at(880.0)
        );
        assert!(at(1760.0) > at(3520.0) + 25.0);
        assert!(
            (-10.0..2.0).contains(&db(&audio[24_000..])),
            "{}",
            db(&audio[24_000..])
        );
    }

    #[test]
    fn consonants_are_hiss() {
        // White noise is bright, as an "s" is. Nothing of the note may be heard in it.
        let mut audio = noise(96_000);
        machine().process(&mut audio);
        let mut pitch = Pitch::new(60.0);
        let voiced = audio
            .iter()
            .filter(|x| pitch.push(**x) && pitch.hz().is_some())
            .count();
        assert!(voiced < 40, "{voiced} of 750");
    }
}
