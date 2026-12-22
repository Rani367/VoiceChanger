//! The user's three sliders for the voice: breath, grit, brightness. They change its colour, never its loudness.

use crate::filter::Ear;
use crate::fx::Effect;
use crate::fx::drive::{Growl, Growler};
use crate::fx::parts::{Noise, Smooth, gain, pull, sane};
use crate::{Block, RATE};
use serde::{Deserialize, Serialize};
use std::f32::consts::PI;

/// Where the sliders are. All at 0 leaves the voice alone, bit for bit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Shape {
    /// 0..1: air between the vocal folds.
    pub breath: f32,
    /// 0..1: folds that beat unevenly.
    pub grit: f32,
    /// -1..1: dark to bright.
    pub brightness: f32,
}

/// Applies a [`Shape`]. No delay.
pub struct Shaper {
    breath: Breath,
    grit: Growler,
    /// Gain of what is above 2.5 kHz. The split has one pole, so that the two parts add up again.
    treble: Smooth,
    bass: f32,
    even: Even,
    /// Samples for which breath and grit still have to run. An unused effect costs nothing.
    left: [usize; 2],
    /// The voice as it came, to compare with.
    dry: [f32; PART],
}

/// Samples between two decisions.
const PART: usize = 32;
/// Pull of a one-pole low-pass at 2.5 kHz.
const SPLIT: f32 = 0.279;

impl Shaper {
    /// Change of the treble at the ends of the slider.
    const BRIGHT_DB: f32 = 10.0;
    /// Until an effect that was turned off has faded to exactly nothing: 0.3 s.
    const FADE: usize = 14_400;

    pub fn new() -> Self {
        let mut grit = Growler::new(Growl {
            depth: 0.9,
            divide: 3.0,
        });
        grit.set_amount(0.0);
        Self {
            breath: Breath::new(),
            grit,
            treble: Smooth::new(1.0, 20.0),
            bass: 0.0,
            even: Even::new(),
            left: [0; 2],
            dry: [0.0; PART],
        }
    }

    /// Glides to the new setting within about 50 ms.
    pub fn set(&mut self, shape: Shape) {
        let (breath, grit) = (shape.breath.clamp(0.0, 1.0), shape.grit.clamp(0.0, 1.0));
        if self.left[0] == 0 {
            self.breath.reset();
        }
        if self.left[1] == 0 {
            self.grit.reset();
        }
        self.breath.amount.set(breath);
        self.grit.set_amount(grit);
        for (left, amount) in self.left.iter_mut().zip([breath, grit]) {
            *left = if amount > 0.0 {
                usize::MAX
            } else {
                (*left).min(Self::FADE)
            };
        }
        self.treble
            .set(gain(shape.brightness.clamp(-1.0, 1.0) * Self::BRIGHT_DB));
    }
}

impl Default for Shaper {
    fn default() -> Self {
        Self::new()
    }
}

impl Block for Shaper {
    fn process(&mut self, audio: &mut [f32]) {
        let mut rest = audio;
        while !rest.is_empty() {
            let (part, later) = rest.split_at_mut(rest.len().min(PART - self.even.heard));
            rest = later;
            part.iter_mut().for_each(|x| *x = sane(*x));
            let dry = &mut self.dry[..part.len()];
            dry.copy_from_slice(part);
            if self.left[1] > 0 {
                self.grit.process(part);
            }
            if self.left[0] > 0 {
                self.breath.process(part);
            }
            for left in self.left.iter_mut().filter(|left| **left <= Self::FADE) {
                *left = left.saturating_sub(part.len());
            }
            for x in &mut *part {
                self.bass += (*x - self.bass) * SPLIT;
                *x += (self.treble.step() - 1.0) * (*x - self.bass);
            }
            self.even.process(dry, part);
        }
    }

    fn reset(&mut self) {
        self.grit.reset();
        self.breath.reset();
        self.treble.jump();
        self.bass = 0.0;
        self.even.reset();
    }
}

/// Gives the changed voice the loudness of the original.
struct Even {
    ears: [Ear; 2],
    /// Power as heard over about half a second of speech, original and changed.
    power: [f64; 2],
    /// Energy of the part being heard, and its samples so far.
    energy: [f64; 2],
    heard: usize,
    /// Where the gain is, and where it will be at the end of this part.
    gain: f32,
    goal: f32,
    step: f32,
    pull: f64,
}

impl Even {
    const SECONDS: f64 = 0.4;
    /// Pauses say nothing about loudness: below about -60 dBFS.
    const SILENCE: f64 = 1e-6;

    fn new() -> Self {
        Self {
            ears: [Ear::new(); 2],
            power: [0.0; 2],
            energy: [0.0; 2],
            heard: 0,
            gain: 1.0,
            goal: 1.0,
            step: 0.0,
            pull: 1.0 - (-(PART as f64) / (Self::SECONDS * RATE as f64)).exp(),
        }
    }

    /// At most the rest of a part. What one part teaches is applied over the next, so blocks of any size give the same.
    fn process(&mut self, dry: &[f32], wet: &mut [f32]) {
        self.energy[0] += self.ears[0].energy(dry);
        self.energy[1] += self.ears[1].energy(wet);
        self.heard += wet.len();
        if self.step != 0.0 || self.gain != 1.0 {
            for x in wet {
                self.gain += self.step;
                *x *= self.gain;
            }
        }
        if self.heard == PART {
            self.learn();
        }
    }

    fn learn(&mut self) {
        let [dry, now] = self.energy.map(|e| e / PART as f64);
        (self.energy, self.heard) = ([0.0; 2], 0);
        if dry > Self::SILENCE {
            self.power[0] += (dry - self.power[0]) * self.pull;
            self.power[1] += (now - self.power[1]) * self.pull;
        }
        let ratio = (self.power[0] + Self::SILENCE) / (self.power[1] + Self::SILENCE);
        // Without any change the two sums agree to the last bit, and the gain is exactly 1.
        let goal = (ratio.sqrt() as f32).clamp(0.25, 4.0);
        self.gain = self.goal;
        self.goal = if (goal - 1.0).abs() < 1e-5 { 1.0 } else { goal };
        self.step = (self.goal - self.gain) / PART as f32;
    }

    fn reset(&mut self) {
        *self = Self::new();
    }
}

const BANDS: usize = 8;
type PerBand = [f32; BANDS];

/// Band-passes side by side, computed together.
#[derive(Clone)]
struct Bank {
    g: PerBand,
    k: f32,
    a: PerBand,
    s: [PerBand; 2],
}

impl Bank {
    fn new(centres: PerBand, q: f32) -> Self {
        let g = centres.map(|hz| (PI * hz / RATE).tan());
        let k = 1.0 / q;
        Self {
            g,
            k,
            a: g.map(|g| 1.0 / (1.0 + g * (g + k))),
            s: [[0.0; BANDS]; 2],
        }
    }

    /// Gain 1 at the centres.
    fn step(&mut self, x: PerBand) -> PerBand {
        let mut out = [0.0; BANDS];
        let [s1, s2] = &mut self.s;
        for b in 0..BANDS {
            let v1 = self.a[b] * (s1[b] + self.g[b] * (x[b] - s2[b]));
            let v2 = s2[b] + self.g[b] * v1;
            s1[b] = 2.0 * v1 - s1[b];
            s2[b] = 2.0 * v2 - s2[b];
            out[b] = self.k * v1;
        }
        out
    }

    fn clear(&mut self) {
        self.s = [[0.0; BANDS]; 2];
    }
}

/// Air: in each band above 1 kHz, part of the voice is replaced by noise that follows its level so closely that
/// it pulses with the vocal folds. The noise has the colour of the voice, and there is none in pauses.
struct Breath {
    amount: Smooth,
    noise: Noise,
    /// Two passes each, or loud vowels would leak into the treble.
    voice: [Bank; 2],
    hiss: [Bank; 2],
    level: PerBand,
    share: PerBand,
    up: f32,
    down: f32,
}

impl Breath {
    fn new() -> Self {
        // 1.2 to 13 kHz in equal steps. Little air at the low end: below 3 kHz real voices stay mostly voice.
        let centres: PerBand =
            std::array::from_fn(|b| 1200.0 * (13_000.0f32 / 1200.0).powf(b as f32 / 7.0));
        Self {
            amount: Smooth::new(0.0, 20.0),
            noise: Noise::new(11),
            voice: [Bank::new(centres, 1.6), Bank::new(centres, 1.6)],
            hiss: [Bank::new(centres, 1.6), Bank::new(centres, 1.6)],
            level: [0.0; BANDS],
            share: centres.map(|hz| (hz / 3500.0).min(1.0)),
            up: pull(0.7),
            down: pull(5.0),
        }
    }

    fn process(&mut self, audio: &mut [f32]) {
        for x in audio {
            let amount = self.amount.step();
            let twice =
                |[first, second]: &mut [Bank; 2], x: f32| second.step(first.step([x; BANDS]));
            let voice = twice(&mut self.voice, *x);
            let hiss = twice(&mut self.hiss, self.noise.step());
            let mut change = 0.0;
            for b in 0..BANDS {
                let power = voice[b] * voice[b];
                let pull = if power > self.level[b] {
                    self.up
                } else {
                    self.down
                };
                self.level[b] += (power - self.level[b]) * pull;
                let share = amount * self.share[b];
                change += share * (HISS * hiss[b] * self.level[b].sqrt() - TAKEN * voice[b]);
            }
            if amount != 0.0 {
                *x += change;
            }
        }
    }

    fn reset(&mut self) {
        self.voice
            .iter_mut()
            .chain(&mut self.hiss)
            .for_each(Bank::clear);
        self.level = [0.0; BANDS];
        self.amount.jump();
    }
}

/// Share of the voice that full breath takes out of a band, and the noise that takes its place.
const TAKEN: f32 = 0.6;
const HISS: f32 = 5.0;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::filter::{Shape as Kind, Svf};
    use crate::fx::testing::{band_level, db, level_at, noise, vowel, without_harmonics};
    use crate::level::loudness;

    const NEUTRAL: Shape = Shape {
        breath: 0.0,
        grit: 0.0,
        brightness: 0.0,
    };

    fn voice(len: usize) -> Vec<f32> {
        vowel(140.0, [650.0, 1300.0, 2600.0], len)
    }

    fn shaped(audio: &[f32], shape: Shape) -> Vec<f32> {
        let mut shaper = Shaper::new();
        shaper.set(shape);
        let mut out = audio.to_vec();
        out.chunks_mut(480).for_each(|b| shaper.process(b));
        out
    }

    /// What is not a harmonic of the voice, above 1.5 kHz, relative to the whole band.
    fn air(audio: &[f32]) -> f32 {
        let mut high = [Svf::new(Kind::HighPass, 1500.0, 0.7, 0.0); 2];
        let band: Vec<f32> = audio
            .iter()
            .map(|&x| crate::fx::filter::in_series(&mut high, x))
            .collect();
        db(&without_harmonics(&band, 140.0)) - db(&band)
    }

    #[test]
    fn at_zero_nothing_changes_not_even_after_use() {
        let audio = [voice(24_000), noise(24_000)].concat();
        assert!(shaped(&audio, NEUTRAL) == audio);

        let mut shaper = Shaper::new();
        shaper.set(Shape {
            breath: 1.0,
            grit: 1.0,
            brightness: -1.0,
        });
        shaper.process(&mut audio.clone());
        shaper.set(NEUTRAL);
        // The loudness match forgets within a few seconds.
        for _ in 0..10 {
            shaper.process(&mut audio.clone());
        }
        let mut out = audio.clone();
        shaper.process(&mut out);
        let off = out
            .iter()
            .zip(&audio)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(off < 1e-5, "{off}");
    }

    #[test]
    fn loudness_stays() {
        for audio in [
            voice(240_000),
            crate::fx::testing::glide(110.0, 220.0, 240_000).0,
        ] {
            let before = loudness(&audio).unwrap();
            for (breath, grit, brightness) in [
                (0.5, 0.0, 0.0),
                (1.0, 0.0, 0.0),
                (0.0, 1.0, 0.0),
                (0.0, 0.0, 1.0),
                (0.0, 0.0, -1.0),
                (1.0, 1.0, 1.0),
            ] {
                let shape = Shape {
                    breath,
                    grit,
                    brightness,
                };
                let change = loudness(&shaped(&audio, shape)).unwrap() - before;
                assert!(change.abs() < 0.5, "{shape:?}: {change} LU");
            }
        }
    }

    #[test]
    fn breath_puts_air_where_the_voice_is() {
        let audio = voice(96_000);
        let [none, half, full] =
            [0.0, 0.5, 1.0].map(|breath| air(&shaped(&audio, Shape { breath, ..NEUTRAL })));
        assert!(
            none < -20.0 && half > none + 5.0 && full > half + 3.0 && full > -6.0,
            "{none} {half} {full}"
        );
        // The colour of the voice stays, and its pitch.
        let out = shaped(
            &audio,
            Shape {
                breath: 1.0,
                ..NEUTRAL
            },
        );
        for hz in [140.0, 650.0, 1300.0, 2600.0] {
            let change = band_level(&out, hz) - band_level(&audio, hz);
            assert!(change.abs() < 6.0, "{hz} Hz: {change}");
        }
        assert!((level_at(&out, 140.0) - level_at(&audio, 140.0)).abs() < 1.0);
        // No voice, no air.
        let mut shaper = Shaper::new();
        shaper.set(Shape {
            breath: 1.0,
            ..NEUTRAL
        });
        shaper.process(&mut audio.clone());
        let mut pause = vec![0.0; 9600];
        shaper.process(&mut pause);
        assert!(db(&pause[2400..]) < -90.0, "{}", db(&pause[2400..]));
    }

    #[test]
    fn grit_adds_tones_between_the_harmonics() {
        let audio = voice(96_000);
        let between = |a: &[f32]| db(&without_harmonics(&a[24_000..], 140.0)) - db(&a[24_000..]);
        let [none, half, full] =
            [0.0, 0.5, 1.0].map(|grit| between(&shaped(&audio, Shape { grit, ..NEUTRAL })));
        assert!(
            none < -35.0 && (-24.0..-8.0).contains(&half) && full > half + 3.0,
            "{none} {half} {full}"
        );
    }

    #[test]
    fn brightness_tilts_both_ways() {
        let audio = noise(96_000);
        for (brightness, low, high) in [(1.0, 6.0, 10.0), (-1.0, -10.0, -5.0)] {
            let out = shaped(
                &audio,
                Shape {
                    brightness,
                    ..NEUTRAL
                },
            );
            let change = |hz| band_level(&out[24_000..], hz) - band_level(&audio[24_000..], hz);
            let tilt = change(8000.0) - change(500.0);
            assert!((low..high).contains(&tilt), "{brightness}: {tilt} dB");
        }
    }

    #[test]
    fn moving_the_sliders_makes_no_click() {
        // A click is energy where a low tone has none.
        let audio = crate::fx::testing::sine(200.0, 96_000);
        let mut shaper = Shaper::new();
        let mut out = audio.clone();
        for (i, block) in out.chunks_mut(480).enumerate() {
            let on = if i % 20 < 10 { 1.0 } else { -1.0 };
            shaper.set(Shape {
                brightness: on,
                ..NEUTRAL
            });
            shaper.process(block);
        }
        let mut high = [Svf::new(Kind::HighPass, 4000.0, 0.7, 0.0); 3];
        let clicks: Vec<f32> = out
            .iter()
            .map(|&x| crate::fx::filter::in_series(&mut high, x))
            .collect();
        let worst = clicks[4800..].iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(worst < 1e-3, "{worst}");
    }
}
