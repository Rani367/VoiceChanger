//! Rooms: single echoes off the nearest walls, and the dense tail behind them.

use super::Effect;
use super::filter::{Shape, Svf, in_series};
use super::parts::{Delay, Follower, Smooth, Wander, gain};
use crate::{Block, RATE};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

/// Distinct echoes, each at (milliseconds, decibels) after the voice.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Echoes {
    pub taps: Vec<(f32, f32)>,
    /// Walls swallow the highs.
    pub low_pass_hz: f32,
}

pub struct EchoFx {
    taps: Vec<(usize, f32)>,
    mix: Smooth,
    delay: Delay,
    filter: Svf,
}

fn samples(ms: f32) -> usize {
    (ms * RATE / 1000.0).round() as usize
}

impl EchoFx {
    pub fn new(set: &Echoes) -> Self {
        let taps: Vec<_> = set
            .taps
            .iter()
            .map(|&(ms, db)| (samples(ms), gain(db)))
            .collect();
        Self {
            delay: Delay::new(taps.iter().map(|t| t.0).max().unwrap_or(0)),
            taps,
            mix: Smooth::new(1.0, 5.0),
            filter: Svf::new(Shape::LowPass, set.low_pass_hz, 0.6, 0.0),
        }
    }
}

impl Effect for EchoFx {
    fn set_amount(&mut self, amount: f32) {
        self.mix.set(amount);
    }
}

impl Block for EchoFx {
    fn process(&mut self, audio: &mut [f32]) {
        for x in audio {
            self.delay.push(self.filter.step(*x));
            let echoes: f32 = self
                .taps
                .iter()
                .map(|&(late, level)| self.delay.back(late) * level)
                .sum();
            *x += echoes * self.mix.step();
        }
    }
    fn reset(&mut self) {
        self.delay.clear();
        self.filter.clear();
    }
}

/// A feedback delay network of 16 lines.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reverb {
    /// Level of the room against the voice, 0..1, whatever the decay.
    pub mix: f32,
    /// Seconds to fall by 60 dB, below 1 kHz and at 4 kHz.
    pub decay_s: f32,
    pub decay_4k_s: f32,
    /// 1 is a hall, 0.3 a small room, 2 a cathedral.
    pub size: f32,
    pub before_ms: f32,
    /// The room gets no bass below this. Keeps long tails from rumbling.
    pub low_cut_hz: f32,
    /// How far the room steps back while someone speaks.
    pub duck_db: f32,
    /// Share of the tail that comes back an octave higher, 0..0.3.
    pub shimmer: f32,
}

const LINES: usize = 16;
/// Samples at size 1. Primes, so that echoes of different lines never fall together.
const LENGTHS: [f32; LINES] = [
    1009.0, 1123.0, 1249.0, 1367.0, 1493.0, 1613.0, 1747.0, 1871.0, 2003.0, 2129.0, 2267.0, 2393.0,
    2521.0, 2657.0, 2789.0, 2917.0,
];
const DIFFUSERS: [usize; 4] = [229, 347, 541, 787];
/// Lines whose length drifts by a few samples, which stops the tail from ringing on fixed notes.
const MOVING: usize = 4;
const DRIFT: f32 = 9.0;

pub struct ReverbFx {
    set: Reverb,
    mix: Smooth,
    before: Delay,
    low_cut: Svf,
    diffusers: [(Delay, usize); 4],
    lines: [Delay; LINES],
    lengths: [f32; LINES],
    drift: [Wander; MOVING],
    /// One-pole per line: gain and memory share. They set how fast lows and highs die.
    gains: [f32; LINES],
    damp: [f32; LINES],
    memory: [f32; LINES],
    /// Undoes the build-up of a long tail, so that `mix` means the same in every room.
    level: f32,
    octave: Octave,
    speech: Follower,
}

/// Coefficient of a one-pole low-pass that loses the ratio `keep` at 4 kHz.
fn damping(keep: f32) -> f32 {
    // |H|^2 = (1-b)^2 / (1 - 2b cos w + b^2) = keep^2, solved for b.
    let cos = (TAU * 4000.0 / RATE).cos();
    let k2 = keep * keep;
    let (a, half) = (1.0 - k2, 1.0 - k2 * cos);
    if a < 1e-6 {
        0.0
    } else {
        (half - (half * half - a * a).max(0.0).sqrt()) / a
    }
}

impl ReverbFx {
    pub fn new(set: Reverb) -> Self {
        let lengths = LENGTHS.map(|l| (l * set.size).max(16.0));
        let after = |seconds: f32| lengths.map(|l| 10f32.powf(-3.0 * l / (RATE * seconds)));
        let (gains, highs) = (after(set.decay_s), after(set.decay_4k_s.min(set.decay_s)));
        let kept = gains.iter().map(|g| g * g).sum::<f32>() / LINES as f32;
        Self {
            set,
            mix: Smooth::new(set.mix, 5.0),
            before: Delay::new(samples(set.before_ms)),
            low_cut: Svf::new(Shape::HighPass, set.low_cut_hz, 0.7, 0.0),
            diffusers: DIFFUSERS.map(|l| {
                let l = (l as f32 * set.size.min(1.0)) as usize;
                (Delay::new(l), l)
            }),
            lines: lengths.map(|l| Delay::new((l + DRIFT) as usize + 2)),
            lengths,
            drift: std::array::from_fn(|i| Wander::new(0.7 + 0.2 * i as f32, 1, 71 + i as u32)),
            gains,
            damp: std::array::from_fn(|i| damping(highs[i] / gains[i])),
            memory: [0.0; LINES],
            level: ((1.0 - kept) / (kept * LINES as f32)).sqrt(),
            octave: Octave::new(),
            speech: Follower::new(15.0, 250.0),
        }
    }
}

/// Walsh-Hadamard: every line hears every other line equally, and no energy is made or lost.
fn mix_lines(x: &mut [f32; LINES]) {
    let mut half = 1;
    while half < LINES {
        for block in x.chunks_exact_mut(2 * half) {
            let (a, b) = block.split_at_mut(half);
            for (a, b) in a.iter_mut().zip(b) {
                (*a, *b) = (*a + *b, *a - *b);
            }
        }
        half *= 2;
    }
    x.iter_mut().for_each(|x| *x *= 0.25);
}

impl Effect for ReverbFx {
    fn set_amount(&mut self, amount: f32) {
        self.mix.set(self.set.mix * amount);
    }
}

impl Block for ReverbFx {
    fn process(&mut self, audio: &mut [f32]) {
        let before = samples(self.set.before_ms);
        let floor = gain(-self.set.duck_db);
        for x in audio {
            self.before.push(*x);
            let mut input = self.low_cut.step(self.before.back(before));
            for (delay, length) in &mut self.diffusers {
                let old = delay.back(*length - 1);
                let new = input - 0.6 * old;
                delay.push(new);
                input = old + 0.6 * new;
            }

            for i in 0..LINES {
                let heard = if i < MOVING {
                    self.lines[i].read(self.lengths[i] + DRIFT * self.drift[i].step())
                } else {
                    self.lines[i].back(self.lengths[i] as usize - 1)
                };
                self.memory[i] += (heard * self.gains[i] - self.memory[i]) * (1.0 - self.damp[i]);
            }
            let mut out = self.memory;
            let mut wet = 0.0;
            for (i, o) in out.iter().enumerate() {
                // Alternating signs: the same tail from every line would add up at the start.
                wet += if i % 2 == 0 { *o } else { -*o };
            }
            if self.set.shimmer > 0.0 {
                input += self.octave.step(wet * self.level) * self.set.shimmer;
            }
            mix_lines(&mut out);
            for (line, o) in self.lines.iter_mut().zip(out) {
                line.push(input + o);
            }

            // Full step back from -30 dBFS on: any speech at its usual level.
            let speaking = (self.speech.step(x.abs()) / 0.03).min(1.0);
            let duck = 1.0 + (floor - 1.0) * speaking;
            *x += wet * self.level * self.mix.step() * duck;
        }
    }
    fn reset(&mut self) {
        self.before.clear();
        self.low_cut.clear();
        self.diffusers.iter_mut().for_each(|d| d.0.clear());
        self.lines.iter_mut().for_each(Delay::clear);
        self.memory = [0.0; LINES];
        self.octave.clear();
        self.speech.value = 0.0;
    }
}

/// Reads the past at double speed with two heads that take turns. Rough on its own, smooth inside a tail.
/// Every round trip moves the sound up an octave and out of the band, so the loop cannot build up.
struct Octave {
    delay: Delay,
    phase: f32,
    band: [Svf; 2],
}

const HEAD: f32 = 2880.0;

impl Octave {
    fn new() -> Self {
        Self {
            delay: Delay::new(HEAD as usize + 2),
            phase: 0.0,
            band: [
                Svf::new(Shape::HighPass, 250.0, 0.7, 0.0),
                Svf::new(Shape::LowPass, 5000.0, 0.7, 0.0),
            ],
        }
    }
    fn clear(&mut self) {
        self.delay.clear();
        self.band.iter_mut().for_each(Svf::clear);
    }
    fn step(&mut self, x: f32) -> f32 {
        self.delay.push(in_series(&mut self.band, x));
        self.phase = (self.phase + 1.0 / HEAD).fract();
        [self.phase, (self.phase + 0.5).fract()]
            .map(|p| self.delay.read(1.0 + (1.0 - p) * HEAD) * (std::f32::consts::PI * p).sin())
            .iter()
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::testing::{db, noise};

    const HALL: Reverb = Reverb {
        mix: 1.0,
        decay_s: 2.0,
        decay_4k_s: 0.8,
        size: 1.0,
        before_ms: 20.0,
        low_cut_hz: 20.0,
        duck_db: 0.0,
        shimmer: 0.0,
    };

    /// Seconds to fall 60 dB in a band, from the slope between -5 and -35 dB of the backward energy sum.
    fn decay(tail: &[f32], hz: f32) -> f32 {
        let mut filters = [Svf::new(Shape::BandPass, hz, 5.0, 0.0); 2];
        let band: Vec<f64> = tail
            .iter()
            .map(|&x| (in_series(&mut filters, x) as f64).powi(2))
            .collect();
        let mut left: Vec<f64> = band
            .iter()
            .rev()
            .scan(0.0, |s, e| {
                *s += e;
                Some(*s)
            })
            .collect();
        left.reverse();
        let when = |db: f64| {
            left.iter()
                .position(|e| 10.0 * (e / left[0]).log10() < db)
                .unwrap() as f32
                / RATE
        };
        (when(-35.0) - when(-5.0)) * 2.0
    }

    #[test]
    fn decays_as_fast_as_it_says() {
        for (low, high, size) in [(2.0, 0.8, 1.0), (0.5, 0.3, 0.4), (4.0, 1.5, 1.6)] {
            let mut audio = vec![0.0; (low * 1.6 * RATE) as usize];
            audio[0] = 1.0;
            ReverbFx::new(Reverb {
                decay_s: low,
                decay_4k_s: high,
                size,
                ..HALL
            })
            .process(&mut audio);
            let (a, b) = (decay(&audio, 400.0), decay(&audio, 4000.0));
            assert!(
                (a / low - 1.0).abs() < 0.15,
                "400 Hz: {a} s instead of {low}"
            );
            assert!(
                (b / high - 1.0).abs() < 0.25,
                "4 kHz: {b} s instead of {high}"
            );
        }
    }

    #[test]
    fn mix_means_the_same_in_every_room() {
        for decay_s in [0.4, 1.5, 5.0] {
            let dry = noise(480_000);
            let mut audio = dry.clone();
            ReverbFx::new(Reverb {
                decay_s,
                decay_4k_s: decay_s,
                ..HALL
            })
            .process(&mut audio);
            let wet: Vec<f32> = audio.iter().zip(&dry).map(|(a, d)| a - d).collect();
            let level = db(&wet[384_000..]) - db(&dry);
            assert!(level.abs() < 1.5, "{decay_s} s: {level} dB");
        }
    }

    #[test]
    fn shimmer_dies_away_too() {
        let mut audio = noise(1_440_000);
        audio[48_000..].fill(0.0);
        ReverbFx::new(Reverb {
            decay_s: 5.0,
            decay_4k_s: 2.5,
            shimmer: 0.3,
            ..HALL
        })
        .process(&mut audio);
        assert!(db(&audio[960_000..]) < -80.0, "{}", db(&audio[960_000..]));
    }

    #[test]
    fn echoes_land_where_they_should() {
        let mut audio = vec![0.0; 9600];
        audio[0] = 1.0;
        EchoFx::new(&Echoes {
            taps: vec![(25.0, -6.0), (110.0, -12.0)],
            low_pass_hz: 20_000.0,
        })
        .process(&mut audio);
        // The low-pass spreads an impulse over a few samples; its sum stays.
        let at = |ms: f32| audio[samples(ms) - 2..samples(ms) + 60].iter().sum::<f32>();
        assert!((at(25.0) - gain(-6.0)).abs() < 0.01 && (at(110.0) - gain(-12.0)).abs() < 0.01);
    }
}
