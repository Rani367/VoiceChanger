//! Lines and places that add their own sound: codecs, static, crackle, bubbles.
//! Added sounds are tied to speech, so that silence in is silence out.

use super::Effect;
use super::parts::{Follower, Noise, Smooth, gain, pull};
use super::resample::Slower;
use crate::{Block, RATE};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

/// A phone line: fewer samples, then fewer steps, spaced closer near silence (mu-law).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Codec {
    /// The sample rate is 48 kHz divided by this: 6 is a classic phone.
    pub divide: usize,
    /// 8 is a classic phone, 5 a bad line.
    pub bits: i32,
}

pub struct CodecFx {
    steps: f32,
    mix: Smooth,
    slower: Slower,
    dry: super::parts::Delay,
}

impl CodecFx {
    pub fn new(set: Codec) -> Self {
        let slower = Slower::new(set.divide.clamp(2, 8), 16);
        Self {
            steps: 2f32.powi(set.bits - 1),
            mix: Smooth::new(1.0, 5.0),
            dry: super::parts::Delay::new(slower.latency()),
            slower,
        }
    }
}

fn through_mu_law(x: f32, steps: f32) -> f32 {
    const MU: f32 = 255.0;
    let packed = (1.0 + MU * x.abs().min(1.0)).ln() / (1.0 + MU).ln();
    let sent = (packed * steps).round() / steps;
    ((sent * (1.0 + MU).ln()).exp() - 1.0).copysign(x) / MU
}

impl Effect for CodecFx {
    fn set_amount(&mut self, amount: f32) {
        self.mix.set(amount);
    }
}

impl Block for CodecFx {
    fn process(&mut self, audio: &mut [f32]) {
        let steps = self.steps;
        for x in audio {
            self.dry.push(*x);
            let wet = self.slower.step(*x, |y| through_mu_law(y, steps));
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
    }
}

/// Knows whether someone is speaking: opens at -45 dBFS, closes 250 ms after the last sound above -52 dBFS.
#[derive(Clone, Copy)]
struct Key {
    level: Follower,
    open: bool,
    quiet: u32,
}

impl Key {
    fn new() -> Self {
        Self {
            level: Follower::new(3.0, 30.0),
            open: false,
            quiet: 0,
        }
    }
    fn step(&mut self, x: f32) -> bool {
        let level = self.level.step(x.abs());
        if level > 0.0056 {
            self.open = true;
        }
        self.quiet = if level > 0.0025 { 0 } else { self.quiet + 1 };
        if self.quiet > 12_000 {
            self.open = false;
        }
        self.open
    }
}

/// Noise of a radio or an old record while someone speaks.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Static {
    /// Steady hiss.
    pub hiss_db: f32,
    /// The short burst when a radio opens, and the longer one when it closes. -120 is off.
    pub click_db: f32,
    /// Dust on a record, pops per second.
    pub crackle: f32,
    pub crackle_db: f32,
}

pub struct StaticFx {
    set: Static,
    amount: Smooth,
    key: Key,
    was_open: bool,
    /// Samples left of the opening or closing burst.
    burst: u32,
    hiss: Smooth,
    noise: Noise,
    dust: Noise,
    pop: f32,
}

impl StaticFx {
    pub fn new(set: Static) -> Self {
        Self {
            set,
            amount: Smooth::new(1.0, 5.0),
            key: Key::new(),
            was_open: false,
            burst: 0,
            hiss: Smooth::new(0.0, 2.0),
            noise: Noise::new(81),
            dust: Noise::new(82),
            pop: 0.0,
        }
    }
}

impl Effect for StaticFx {
    fn set_amount(&mut self, amount: f32) {
        self.amount.set(amount);
    }
}

impl Block for StaticFx {
    fn process(&mut self, audio: &mut [f32]) {
        let (hiss, click) = (
            1.73 * gain(self.set.hiss_db),
            1.73 * gain(self.set.click_db),
        );
        let (chance, pop) = (self.set.crackle * 2.0 / RATE, gain(self.set.crackle_db));
        for x in audio {
            let open = self.key.step(*x);
            if open != self.was_open {
                self.was_open = open;
                self.burst = if open { 2400 } else { 5760 };
            }
            self.burst = self.burst.saturating_sub(1);
            self.hiss.set(if self.burst > 0 {
                click.max(hiss)
            } else if open {
                hiss
            } else {
                0.0
            });
            self.pop *= 0.8;
            if open && self.dust.step().abs() < 0.5 * chance {
                // Mostly small, now and then a big one.
                let size = self.dust.step();
                self.pop += size * size.abs() * pop;
            }
            *x += (self.noise.step() * self.hiss.step() + self.pop) * self.amount.step();
        }
    }
    fn reset(&mut self) {
        self.key = Key::new();
        self.was_open = false;
        self.burst = 0;
        self.pop = 0.0;
    }
}

/// Bubbles that rise with each syllable.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bubbles {
    pub db: f32,
}

#[derive(Clone, Copy, Default)]
struct Bubble {
    level: f32,
    hz: f32,
    phase: f32,
    wait: u32,
}

pub struct BubbleFx {
    amount: Smooth,
    level: f32,
    fast: Follower,
    slow: Follower,
    rest: u32,
    chance: Noise,
    bubbles: [Bubble; 6],
    next: usize,
}

impl BubbleFx {
    pub fn new(set: Bubbles) -> Self {
        Self {
            amount: Smooth::new(1.0, 5.0),
            level: gain(set.db),
            fast: Follower::new(5.0, 40.0),
            slow: Follower::new(120.0, 200.0),
            rest: 0,
            chance: Noise::new(91),
            bubbles: [Bubble::default(); 6],
            next: 0,
        }
    }
}

impl Effect for BubbleFx {
    fn set_amount(&mut self, amount: f32) {
        self.amount.set(amount);
    }
}

impl Block for BubbleFx {
    fn process(&mut self, audio: &mut [f32]) {
        let fade = pull(18.0);
        let rise = 14.0 / RATE;
        for x in audio {
            let (fast, slow) = (self.fast.step(x.abs()), self.slow.step(x.abs()));
            self.rest = self.rest.saturating_sub(1);
            if self.rest == 0 && fast > 0.01 && fast > 1.8 * slow {
                // Two or three small ones after another.
                let count = if self.chance.step() > 0.0 { 3 } else { 2 };
                for i in 0..count {
                    let (size, late) = (self.chance.step().abs(), self.chance.step().abs());
                    self.bubbles[self.next] = Bubble {
                        level: self.level * (1.0 - 0.6 * size),
                        hz: 380.0 + 700.0 * size,
                        phase: 0.0,
                        wait: i * 2600 + (1500.0 * late) as u32,
                    };
                    self.next = (self.next + 1) % self.bubbles.len();
                }
                self.rest = 9600 + (9600.0 * self.chance.step().abs()) as u32;
            }
            let mut sum = 0.0;
            for b in &mut self.bubbles {
                if b.wait > 0 {
                    b.wait -= 1;
                } else if b.level > 1e-5 {
                    // A rising note that dies: a bubble gets stiffer as it nears the surface.
                    b.phase = (b.phase + b.hz / RATE).fract();
                    b.hz += b.hz * rise;
                    sum += (TAU * b.phase).sin() * b.level;
                    b.level -= b.level * fade;
                }
            }
            *x += sum * self.amount.step();
        }
    }
    fn reset(&mut self) {
        self.bubbles = [Bubble::default(); 6];
        self.fast.value = 0.0;
        self.slow.value = 0.0;
        self.rest = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::testing::{db, response, sine, vowel};

    #[test]
    fn codec_has_the_noise_of_eight_bits() {
        let mut codec = CodecFx::new(Codec { divide: 6, bits: 8 });
        let mut input = sine(700.0, 48_000);
        input.iter_mut().for_each(|x| *x *= 0.3);
        let mut out = input.clone();
        codec.process(&mut out);
        let error: Vec<f32> = (9600..48_000)
            .map(|i| out[i] - input[i - codec.latency()])
            .collect();
        let ratio = db(&input) - db(&error);
        assert!((34.0..42.0).contains(&ratio), "{ratio} dB");
        assert!(response(&mut CodecFx::new(Codec { divide: 6, bits: 8 }), 5000.0) < -30.0);
    }

    #[test]
    fn noise_comes_and_goes_with_speech() {
        let set = Static {
            hiss_db: -40.0,
            click_db: -20.0,
            crackle: 20.0,
            crackle_db: -10.0,
        };
        let mut speech = vowel(120.0, [500.0, 1500.0, 2500.0], 48_000);
        let clean = [
            vec![0.0; 24_000],
            std::mem::take(&mut speech),
            vec![0.0; 96_000],
        ]
        .concat();
        let mut audio = clean.clone();
        StaticFx::new(set).process(&mut audio);
        let added: Vec<f32> = audio.iter().zip(&clean).map(|(a, c)| a - c).collect();
        assert_eq!(db(&added[..24_000]), db(&[0.0]), "nothing before speech");
        assert!(db(&added[24_000..26_000]) > -26.0, "opening burst");
        assert!(
            (db(&added[36_000..70_000]) + 38.0).abs() < 4.0,
            "bed: {}",
            db(&added[36_000..70_000])
        );
        assert!(
            db(&added[120_000..]) < -120.0,
            "silent again: {}",
            db(&added[120_000..])
        );
    }

    #[test]
    fn bubbles_follow_syllables() {
        let word = |n| vowel(120.0, [500.0, 1500.0, 2500.0], n);
        let clean = [
            vec![0.0; 24_000],
            word(9600),
            vec![0.0; 24_000],
            word(9600),
            vec![0.0; 48_000],
        ]
        .concat();
        let mut audio = clean.clone();
        BubbleFx::new(Bubbles { db: -20.0 }).process(&mut audio);
        let added: Vec<f32> = audio.iter().zip(&clean).map(|(a, c)| a - c).collect();
        assert_eq!(db(&added[..24_000]), db(&[0.0]));
        assert!(db(&added[24_000..40_000]) > -45.0 && db(&added[57_600..75_000]) > -45.0);
        assert!(db(&added[96_000..]) < -90.0);
    }
}
