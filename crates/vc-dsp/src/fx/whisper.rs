//! Whisper: the shape of the mouth from the voice, the sound from breath instead of vocal folds.

use super::Effect;
use super::parts::{Delay, Noise, Smooth, dot};
use super::resample::Slower;
use crate::Block;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Whisper {
    pub mix: f32,
}

/// Runs at 24 kHz, where linear prediction spends its poles on speech.
const FACTOR: usize = 2;
const ORDER: usize = 28;
/// 20 ms of speech, looked at every 2.5 ms.
const WINDOW: usize = 480;
const HOP: usize = 60;
const EMPHASIS: f32 = 0.9;

pub struct Whisperer {
    set: Whisper,
    mix: Smooth,
    slower: Slower,
    dry: Delay,
    core: Core,
}

struct Core {
    past: Box<[f32]>,
    window: Box<[f32]>,
    lag_window: [f32; ORDER + 1],
    /// Reflection coefficients now and at the end of this hop. Between two stable sets every blend is stable.
    now: [f32; ORDER],
    next: [f32; ORDER],
    /// Memory of the two lattice filters: one takes the mouth away, the other puts it back.
    take: [f32; ORDER],
    give: [f32; ORDER],
    at: usize,
    last_in: f32,
    last_out: f32,
    /// Power of the breath, smoothed twice so that the beat of the vocal folds is gone.
    power: [f32; 2],
    /// Power of the voice and of the breath through the mouth.
    loudness: [f32; 2],
    noise: Noise,
}

impl Core {
    fn new() -> Self {
        // Leans towards the newest speech: a symmetric window would describe the mouth 10 ms ago.
        let window = (0..WINDOW).map(|i| {
            let (rise, fall) = (WINDOW * 3 / 4, WINDOW / 4);
            let t = if i < rise {
                i as f32 / rise as f32
            } else {
                (WINDOW - i) as f32 / fall as f32
            };
            0.5 - 0.5 * (std::f32::consts::PI * t).cos()
        });
        Self {
            past: vec![0.0; WINDOW].into(),
            window: window.collect(),
            // Blurs the spectrum by about 60 Hz, so that single harmonics are not mistaken for resonances.
            lag_window: std::array::from_fn(|i| {
                (-0.5 * (std::f32::consts::TAU * 60.0 * i as f32 / 24_000.0).powi(2)).exp()
            }),
            now: [0.0; ORDER],
            next: [0.0; ORDER],
            take: [0.0; ORDER],
            give: [0.0; ORDER],
            at: 0,
            last_in: 0.0,
            last_out: 0.0,
            power: [0.0; 2],
            loudness: [0.0; 2],
            noise: Noise::new(61),
        }
    }

    /// Levinson's recursion on the newest window.
    fn look(&mut self) {
        let mut x = [0.0f32; WINDOW];
        for i in 0..WINDOW {
            x[i] = self.past[i] * self.window[i];
        }
        let mut r = [0.0f64; ORDER + 1];
        for (lag, r) in r.iter_mut().enumerate() {
            *r = (dot(&x[lag..], &x[..WINDOW - lag]) * self.lag_window[lag]) as f64;
        }
        r[0] = r[0] * 1.0001 + 1e-9;
        let (mut a, mut error) = ([0.0f64; ORDER + 1], r[0]);
        a[0] = 1.0;
        for m in 1..=ORDER {
            let k = -(0..m).map(|i| a[i] * r[m - i]).sum::<f64>() / error;
            let before = a;
            for i in 1..=m {
                a[i] = before[i] + k * before[m - i];
            }
            error *= 1.0 - k * k;
            self.next[m - 1] = k.clamp(-0.999, 0.999) as f32;
        }
    }

    fn step(&mut self, input: f32) -> f32 {
        let x = input - EMPHASIS * self.last_in;
        self.last_in = input;
        self.past[WINDOW - HOP + self.at] = x;
        self.at += 1;
        if self.at == HOP {
            self.look();
            self.past.copy_within(HOP.., 0);
            self.at = 0;
        }
        for i in 0..ORDER {
            self.now[i] += (self.next[i] - self.now[i]) * (3.0 / HOP as f32);
        }

        // Take the mouth away from the voice: what is left is the sound of the vocal folds.
        let (mut forward, mut held) = (x, x);
        for (k, stored) in self.now.iter().zip(&mut self.take) {
            let back = std::mem::replace(stored, held);
            held = back + k * forward;
            forward += k * back;
        }
        const SETTLE: f32 = 0.0083; // 5 ms
        self.power[0] += (forward * forward - self.power[0]) * SETTLE;
        self.power[1] += (self.power[0] - self.power[1]) * SETTLE;

        // Breath of the same strength, through the same mouth.
        let mut y = 1.73 * self.noise.step() * self.power[1].sqrt();
        for m in (0..ORDER).rev() {
            let back = self.give[m];
            y -= self.now[m] * back;
            if m + 1 < ORDER {
                self.give[m + 1] = back + self.now[m] * y;
            }
        }
        self.give[0] = y;
        self.last_out = y + EMPHASIS * self.last_out;

        // As loud as the voice at every moment: breath through a narrow resonance can be far louder than a harmonic
        // next to it.
        let [voice, breath] = &mut self.loudness;
        *voice += (input * input - *voice) * SETTLE;
        *breath += (self.last_out * self.last_out - *breath) * SETTLE;
        self.last_out * (*voice / (*breath + 1e-12)).sqrt().min(2.0)
    }
}

impl Whisperer {
    pub fn new(set: Whisper) -> Self {
        let slower = Slower::new(FACTOR, 16);
        Self {
            set,
            mix: Smooth::new(set.mix, 5.0),
            dry: Delay::new(slower.latency()),
            slower,
            core: Core::new(),
        }
    }
}

impl Effect for Whisperer {
    fn set_amount(&mut self, amount: f32) {
        self.mix.set(self.set.mix * amount);
    }
}

impl Block for Whisperer {
    fn process(&mut self, audio: &mut [f32]) {
        for x in audio {
            self.dry.push(*x);
            let wet = self.slower.step(*x, |y| self.core.step(y));
            let dry = self.dry.back(self.slower.latency());
            *x = dry + (wet - dry) * self.mix.step();
        }
    }
    fn latency(&self) -> usize {
        self.slower.latency()
    }
    fn reset(&mut self) {
        self.slower.clear();
        self.dry.clear();
        let core = &mut self.core;
        core.past.fill(0.0);
        core.loudness = [0.0; 2];
        (core.now, core.next) = ([0.0; ORDER], [0.0; ORDER]);
        (core.take, core.give) = ([0.0; ORDER], [0.0; ORDER]);
        (core.last_in, core.last_out, core.power, core.at) = (0.0, 0.0, [0.0; 2], 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::pitch::Pitch;
    use crate::fx::testing::{band_level, db, vowel};

    #[test]
    fn keeps_the_vowel_and_loses_the_pitch() {
        for hz in [120.0, 240.0] {
            for formants in [
                [300.0, 870.0, 2240.0],
                [730.0, 1090.0, 2440.0],
                [270.0, 2290.0, 3010.0],
            ] {
                let voice = vowel(hz, formants, 96_000);
                let mut out = voice.clone();
                Whisperer::new(Whisper { mix: 1.0 }).process(&mut out);
                let (voice, out) = (&voice[24_000..], &out[24_000..]);

                // Noise through a narrow resonance can look periodic for a moment, but hardly ever at the old pitch.
                let mut pitch = Pitch::new(60.0);
                let old = |found: f32| (found / hz - 1.0).abs() < 0.05;
                let heard = out
                    .iter()
                    .filter(|x| pitch.push(**x) && pitch.hz().is_some_and(old))
                    .count();
                assert!(
                    heard < 34,
                    "{hz} Hz {formants:?}: old pitch heard {heard} times in 562"
                );

                // Third-octave levels up to 4 kHz, against the mean difference.
                let bands = (0..15).map(|i| 200.0 * (i as f32 / 3.45).exp2());
                let off: Vec<f32> = bands
                    .filter(|b| *b < 4000.0)
                    .map(|b| band_level(out, b) - band_level(voice, b))
                    .collect();
                let mean = off.iter().sum::<f32>() / off.len() as f32;
                let spread =
                    (off.iter().map(|o| (o - mean).powi(2)).sum::<f32>() / off.len() as f32).sqrt();
                assert!(
                    spread < 4.0,
                    "{hz} Hz {formants:?}: spectrum differs by {spread} dB: {off:?}"
                );
                assert!((db(out) - db(voice)).abs() < 3.0, "{}", db(out) - db(voice));
            }
        }
    }

    #[test]
    fn dry_and_wet_line_up() {
        let mut w = Whisperer::new(Whisper { mix: 0.0 });
        let mut audio = vec![0.0; 200];
        audio[50] = 1.0;
        w.process(&mut audio);
        assert_eq!(audio.iter().position(|x| *x > 0.5), Some(50 + w.latency()));
    }
}
