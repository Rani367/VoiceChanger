//! Short moving delays: chorus, wobble, comb.

use super::Effect;
use super::parts::{Delay, Smooth, Wander};
use crate::{Block, RATE};
use serde::{Deserialize, Serialize};

fn samples(ms: f32) -> f32 {
    ms * RATE / 1000.0
}

/// Two extra voices, each a little late and drifting on its own.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chorus {
    pub mix: f32,
    /// How far each copy drifts, in milliseconds.
    pub depth_ms: f32,
    pub rate_hz: f32,
}

pub struct ChorusFx {
    set: Chorus,
    mix: Smooth,
    delay: Delay,
    drift: [Wander; 2],
}

const CHORUS_MS: [f32; 2] = [11.0, 17.0];

impl ChorusFx {
    pub fn new(set: Chorus) -> Self {
        Self {
            set,
            mix: Smooth::new(set.mix, 5.0),
            delay: Delay::new(samples(CHORUS_MS[1] + set.depth_ms) as usize + 2),
            drift: [
                Wander::new(set.rate_hz, 1, 21),
                Wander::new(set.rate_hz * 1.3, 1, 22),
            ],
        }
    }
}

impl Effect for ChorusFx {
    fn set_amount(&mut self, amount: f32) {
        self.mix.set(self.set.mix * amount);
    }
}

impl Block for ChorusFx {
    fn process(&mut self, audio: &mut [f32]) {
        for x in audio {
            self.delay.push(*x);
            let mut wet = 0.0;
            for (drift, ms) in self.drift.iter_mut().zip(CHORUS_MS) {
                wet += self
                    .delay
                    .read(samples((ms + self.set.depth_ms * drift.step()).max(0.1)));
            }
            *x += wet * self.mix.step();
        }
    }
    fn reset(&mut self) {
        self.delay.clear();
    }
}

/// Pitch that will not hold still, by at most `cents` either way.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wobble {
    pub cents: f32,
    pub rate_hz: f32,
}

pub struct Wobbler {
    set: Wobble,
    /// Delay in the middle of the movement, and how far it swings.
    middle: f32,
    swing: Smooth,
    delay: Delay,
    drift: Wander,
}

impl Wobbler {
    pub fn new(set: Wobble) -> Self {
        // `Wander` moves by at most 2 per period on a curve whose steepest slope is 1.5 times its mean.
        let steepest = 3.0 * set.rate_hz / RATE;
        let swing = ((set.cents / 1200.0).exp2() - 1.0) / steepest;
        let middle = swing.ceil() + 1.0;
        Self {
            set,
            middle,
            swing: Smooth::new(swing, 20.0),
            delay: Delay::new(2 * middle as usize + 2),
            drift: Wander::new(set.rate_hz, 1, 31),
        }
    }
}

impl Effect for Wobbler {
    fn set_amount(&mut self, amount: f32) {
        self.swing.set((self.middle - 1.0) * amount);
    }
}

impl Block for Wobbler {
    fn process(&mut self, audio: &mut [f32]) {
        for x in audio {
            self.delay.push(*x);
            *x = self
                .delay
                .read(self.middle + self.swing.step() * self.drift.step());
        }
    }
    fn latency(&self) -> usize {
        self.middle as usize
    }
    fn reset(&mut self) {
        self.delay.clear();
        self.drift = Wander::new(self.set.rate_hz, 1, 31);
    }
}

/// A short echo fed back into itself: speech through a pipe, or a machine's resonance.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Comb {
    pub ms: f32,
    pub feedback: f32,
    /// How far the length drifts, 0..1 of `ms`, and how often it turns.
    pub drift: f32,
    pub rate_hz: f32,
    pub mix: f32,
}

pub struct CombFx {
    set: Comb,
    mix: Smooth,
    delay: Delay,
    drift: Wander,
}

impl CombFx {
    pub fn new(set: Comb) -> Self {
        Self {
            set: Comb {
                feedback: set.feedback.clamp(-0.95, 0.95),
                ..set
            },
            mix: Smooth::new(set.mix, 5.0),
            delay: Delay::new(samples(set.ms * (1.0 + set.drift)) as usize + 2),
            drift: Wander::new(set.rate_hz, 1, 41),
        }
    }
}

impl Effect for CombFx {
    fn set_amount(&mut self, amount: f32) {
        self.mix.set(self.set.mix * amount);
    }
}

impl Block for CombFx {
    fn process(&mut self, audio: &mut [f32]) {
        for x in audio {
            let length = samples(self.set.ms * (1.0 + self.set.drift * self.drift.step()));
            // One less, because this sample is pushed after the read.
            let echo = self.delay.read((length - 1.0).max(1.0));
            self.delay.push(*x + echo * self.set.feedback);
            *x += echo * self.mix.step();
        }
    }
    fn reset(&mut self) {
        self.delay.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::pitch::Pitch;
    use crate::fx::testing::{response, sine, vowel};

    #[test]
    fn comb_rings_at_its_length() {
        let comb = || {
            CombFx::new(Comb {
                ms: 4.0,
                feedback: 0.5,
                drift: 0.0,
                rate_hz: 0.1,
                mix: 0.5,
            })
        };
        // Echo gain 0.5 / (1 - 0.5) on the teeth, 0.5 / (1 + 0.5) between them, in and out of step.
        assert!((response(&mut comb(), 1000.0) - 20.0 * 2.0f32.log10()).abs() < 0.2);
        assert!((response(&mut comb(), 1125.0) - 20.0 * (2.0f32 / 3.0).log10()).abs() < 0.2);
    }

    #[test]
    fn wobble_stays_within_its_cents() {
        let mut pitch = Pitch::new(60.0);
        let mut audio = vowel(200.0, [500.0, 1500.0, 2500.0], 144_000);
        Wobbler::new(Wobble {
            cents: 30.0,
            rate_hz: 3.0,
        })
        .process(&mut audio);
        let mut widest = 0.0f32;
        for (i, x) in audio.into_iter().enumerate() {
            if pitch.push(x) && i > 9600 {
                widest = widest.max((1200.0 * (pitch.hz().expect("voiced") / 200.0).log2()).abs());
            }
        }
        assert!((8.0..34.0).contains(&widest), "{widest}");
    }

    #[test]
    fn wobble_reports_its_middle_delay() {
        let mut w = Wobbler::new(Wobble {
            cents: 15.0,
            rate_hz: 1.0,
        });
        w.set_amount(0.0);
        w.swing.jump();
        let mut audio = vec![0.0; 2000];
        audio[100] = 1.0;
        w.process(&mut audio);
        assert_eq!(
            audio.iter().position(|x| x.abs() > 0.5),
            Some(100 + w.latency())
        );
    }

    #[test]
    fn chorus_adds_copies_of_the_same_level() {
        let mut audio = sine(440.0, 96_000);
        ChorusFx::new(Chorus {
            mix: 0.5,
            depth_ms: 1.5,
            rate_hz: 0.8,
        })
        .process(&mut audio);
        let windows: Vec<f32> = audio[9600..]
            .chunks(4800)
            .map(crate::fx::testing::db)
            .collect();
        let (low, high) = windows
            .iter()
            .fold((f32::MAX, f32::MIN), |(l, h), &v| (l.min(v), h.max(v)));
        // Copies at half level moving in and out of step: between 1 - 0.9 and 1 + 1 times the tone.
        assert!(high < 3.1 && high - low > 3.0, "{low} {high}");
    }
}
