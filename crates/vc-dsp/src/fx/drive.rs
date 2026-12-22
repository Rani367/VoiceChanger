//! Level and grit: compression, saturation, growl.

use super::Effect;
use super::filter::{Shape, Svf};
use super::parts::{Follower, Smooth, Wander, gain, pull};
use super::pitch::Pitch;
use super::resample::Faster;
use crate::{Block, RATE};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

/// A compressor: evens out the level above `threshold_db`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Squash {
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
}

pub struct Compressor {
    set: Squash,
    slope: f32,
    level: f32,
    reduction: Follower,
}

impl Compressor {
    pub fn new(set: Squash) -> Self {
        Self {
            set,
            slope: 1.0 - 1.0 / set.ratio,
            level: 0.0,
            reduction: Follower::new(set.attack_ms, set.release_ms),
        }
    }
}

impl Effect for Compressor {
    fn set_amount(&mut self, amount: f32) {
        self.slope = (1.0 - 1.0 / self.set.ratio) * amount;
    }
}

impl Block for Compressor {
    fn process(&mut self, audio: &mut [f32]) {
        let average = pull(5.0);
        for x in audio {
            self.level += (*x * *x - self.level) * average;
            let over = (10.0 * (self.level + 1e-12).log10() - self.set.threshold_db).max(0.0);
            *x *= gain(-self.reduction.step(over * self.slope));
        }
    }
    fn reset(&mut self) {
        self.level = 0.0;
        self.reduction.value = 0.0;
    }
}

/// Soft saturation at four times the rate. `bias` makes it lopsided, which adds even harmonics: warmer, or broken.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Drive {
    pub db: f32,
    pub bias: f32,
}

pub struct Saturator {
    push: f32,
    level: f32,
    bias: f32,
    mix: Smooth,
    faster: Faster,
    dry: super::parts::Delay,
    dc: Svf,
}

/// Close to tanh and much cheaper. Flat at both ends.
fn soft(x: f32) -> f32 {
    let x = x.clamp(-3.0, 3.0);
    x * (27.0 + x * x) / (27.0 + 9.0 * x * x)
}

impl Saturator {
    pub fn new(set: Drive) -> Self {
        let push = gain(set.db);
        // Speech at its usual level (about 0.14 at the peaks of a quiet word) comes out as loud as it went in.
        let level = 0.14
            / (soft(0.14 * push + set.bias) - soft(set.bias))
                .abs()
                .max(1e-3);
        let faster = Faster::new();
        Self {
            push,
            level,
            bias: set.bias,
            mix: Smooth::new(1.0, 5.0),
            dry: super::parts::Delay::new(faster.latency()),
            faster,
            dc: Svf::new(Shape::HighPass, 20.0, 0.7, 0.0),
        }
    }
}

impl Effect for Saturator {
    fn set_amount(&mut self, amount: f32) {
        self.mix.set(amount);
    }
}

impl Block for Saturator {
    fn process(&mut self, audio: &mut [f32]) {
        let (push, bias, rest) = (self.push, self.bias, soft(self.bias));
        for x in audio {
            self.dry.push(*x);
            let wet = self.faster.step(*x, |y| soft(y * push + bias) - rest) * self.level;
            let dry = self.dry.back(self.faster.latency());
            *x = dry + (self.dc.step(wet) - dry) * self.mix.step();
        }
    }
    fn latency(&self) -> usize {
        self.faster.latency()
    }
    fn reset(&mut self) {
        self.faster.clear();
        self.dry.clear();
        self.dc.clear();
    }
}

/// A rough voice: slow vibration at a fraction of the pitch, as when the false vocal folds join in.
/// Only the harmonics above the fourth are roughened, which keeps the pitch and the words (method of ANGUS).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Growl {
    /// 0.75 is a clear growl.
    pub depth: f32,
    /// Pulses of the voice per vibration, 2 to 4.
    pub divide: f32,
}

pub struct Growler {
    set: Growl,
    amount: f32,
    pitch: Pitch,
    phase: f32,
    step: f32,
    depth: Smooth,
    uneven: Wander,
    filter: Svf,
}

impl Growler {
    pub fn new(set: Growl) -> Self {
        Self {
            set,
            amount: 1.0,
            pitch: Pitch::new(60.0),
            phase: 0.0,
            step: 0.0,
            depth: Smooth::new(0.0, 15.0),
            uneven: Wander::new(12.0, 1, 5),
            filter: Svf::new(Shape::HighPass, 400.0, 0.7, 0.0),
        }
    }
}

impl Effect for Growler {
    fn set_amount(&mut self, amount: f32) {
        self.amount = amount;
    }
}

impl Block for Growler {
    fn process(&mut self, audio: &mut [f32]) {
        for x in audio {
            if self.pitch.push(*x) {
                if let Some(hz) = self.pitch.hz() {
                    self.step = hz / self.set.divide / RATE;
                    self.filter.tune(Shape::HighPass, 4.0 * hz, 0.7, 0.0);
                }
                self.depth.set(if self.pitch.hz().is_some() {
                    self.set.depth * self.amount
                } else {
                    0.0
                });
            }
            // Throats are not oscillators: let both the speed and the depth stray.
            let uneven = self.uneven.step();
            self.phase = (self.phase + self.step * (1.0 + 0.06 * uneven)).fract();
            let shake = (TAU * self.phase).cos() * (1.0 + 0.3 * uneven);
            *x += self.filter.step(*x * shake) * self.depth.step();
        }
    }
    fn reset(&mut self) {
        self.pitch.clear();
        self.filter.clear();
        self.depth.set(0.0);
        self.depth.jump();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::testing::{db, level_at, sine, vowel, without_harmonics};

    #[test]
    fn compressor_halves_what_is_over_the_threshold() {
        let set = Squash {
            threshold_db: -30.0,
            ratio: 2.0,
            attack_ms: 5.0,
            release_ms: 100.0,
        };
        for (level, want) in [(-40.0, -40.0), (-20.0, -25.0), (-10.0, -20.0)] {
            let mut audio = sine(300.0, 48_000);
            audio.iter_mut().for_each(|x| *x *= gain(level + 3.01));
            Compressor::new(set).process(&mut audio);
            assert!(
                (db(&audio[24_000..]) - want).abs() < 0.5,
                "{level}: {}",
                db(&audio[24_000..])
            );
        }
    }

    #[test]
    fn saturation_adds_harmonics_and_nothing_else() {
        // The 3rd to 5th harmonics of 7 kHz lie above 20 kHz; without oversampling they fold back to 1-20 kHz.
        let mut audio = sine(7000.0, 48_000);
        audio.iter_mut().for_each(|x| *x *= 0.5);
        let mut naive = audio.clone();
        let set = Drive {
            db: 12.0,
            bias: 0.0,
        };
        Saturator::new(set).process(&mut audio);
        naive.iter_mut().for_each(|x| *x = soft(*x * gain(12.0)));
        let folded = |a: &[f32]| level_at(&a[4800..], 13_000.0) - level_at(&a[4800..], 7000.0);
        assert!(
            folded(&naive) > -45.0,
            "the test tone must be able to fail: {}",
            folded(&naive)
        );
        assert!(folded(&audio) < -60.0, "{}", folded(&audio));
        let mut low = sine(500.0, 48_000);
        low.iter_mut().for_each(|x| *x *= 0.5);
        Saturator::new(set).process(&mut low);
        assert!(level_at(&low[4800..], 1500.0) - level_at(&low[4800..], 500.0) > -20.0);
    }

    #[test]
    fn saturation_reports_its_delay() {
        let mut s = Saturator::new(Drive { db: 0.0, bias: 0.0 });
        let mut audio = vec![0.0; 400];
        audio[100] = 0.1;
        s.process(&mut audio);
        let peak = (0..400)
            .max_by(|&a, &b| audio[a].abs().total_cmp(&audio[b].abs()))
            .unwrap();
        assert_eq!(peak, 100 + s.latency());
    }

    #[test]
    fn growl_roughens_only_high_harmonics() {
        let voice = vowel(120.0, [700.0, 1200.0, 2600.0], 96_000);
        let mut rough = voice.clone();
        Growler::new(Growl {
            depth: 0.75,
            divide: 3.0,
        })
        .process(&mut rough);
        let tail = &rough[24_000..];
        // New energy between the harmonics, at the scale ANGUS found natural.
        let between = db(&without_harmonics(tail, 120.0)) - db(tail);
        assert!((-16.0..-4.0).contains(&between), "{between}");
        // None of it below the fourth harmonic, where the pitch is heard.
        let low = |a: &[f32]| level_at(a, 160.0) - level_at(a, 120.0);
        assert!(low(tail) < -25.0, "{}", low(tail));
        let mut hiss = crate::fx::testing::noise(48_000);
        let before = hiss.clone();
        Growler::new(Growl {
            depth: 0.75,
            divide: 3.0,
        })
        .process(&mut hiss);
        assert!((db(&hiss) - db(&before)).abs() < 0.3);
    }
}
