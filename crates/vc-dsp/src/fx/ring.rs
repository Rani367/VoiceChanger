//! Moving the whole spectrum by a fixed number of hertz, which no throat can do: ring modulation and
//! single-sideband shifting.

use super::Effect;
use super::parts::{Smooth, Wander};
use super::resample::Faster;
use crate::{Block, RATE};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

/// Multiplies the voice with a low tone through a model of a diode ring.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ring {
    pub hz: f32,
    pub mix: f32,
}

pub struct RingModulator {
    set: Ring,
    phase: f32,
    drift: Wander,
    mix: Smooth,
    faster: Faster,
    dry: super::parts::Delay,
}

impl RingModulator {
    pub fn new(set: Ring) -> Self {
        let faster = Faster::new();
        Self {
            set,
            phase: 0.0,
            drift: Wander::new(1.5, 1, 7),
            mix: Smooth::new(set.mix, 5.0),
            dry: super::parts::Delay::new(faster.latency()),
            faster,
        }
    }
}

/// Current through a diode pair, a curve that turns into a line (Parker's model).
fn diode(v: f32) -> f32 {
    const ON: f32 = 0.2;
    const LINE: f32 = 0.4;
    let over = v.abs() - ON;
    if over <= 0.0 {
        0.0
    } else if v.abs() <= LINE {
        over * over / (2.0 * (LINE - ON))
    } else {
        v.abs() - LINE + (LINE - ON) / 2.0
    }
}

impl Effect for RingModulator {
    fn set_amount(&mut self, amount: f32) {
        self.mix.set(self.set.mix * amount);
    }
}

impl Block for RingModulator {
    fn process(&mut self, audio: &mut [f32]) {
        for x in audio {
            self.dry.push(*x);
            let hz = self.set.hz * (1.0 + 0.03 * self.drift.step());
            self.phase = (self.phase + hz / RATE).fract();
            let carrier = (TAU * self.phase).sin();
            // Doubled going in and out so that speech reaches the straight part of the diodes.
            let wet = self.faster.step(*x, |y| {
                let y = 2.0 * y;
                diode(carrier + 0.5 * y) - diode(carrier - 0.5 * y)
            });
            let dry = self.dry.back(self.faster.latency());
            *x = dry + (0.7 * wet - dry) * self.mix.step();
        }
    }
    fn latency(&self) -> usize {
        self.faster.latency()
    }
    fn reset(&mut self) {
        self.faster.clear();
        self.dry.clear();
    }
}

/// Adds `hz` to every frequency. Harmonics stop being multiples of each other.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slide {
    pub hz: f32,
    pub mix: f32,
}

pub struct Slider {
    set: Slide,
    hz: Smooth,
    mix: Smooth,
    phase: f32,
    /// Two chains of all-passes whose outputs stay a quarter turn apart (Niemitalo's coefficients).
    real: [AllPass; 4],
    imaginary: [AllPass; 4],
    late: f32,
}

#[derive(Clone, Copy, Default)]
struct AllPass {
    c: f32,
    x: [f32; 2],
    y: [f32; 2],
}

impl AllPass {
    fn step(&mut self, x: f32) -> f32 {
        let y = self.c * (x + self.y[1]) - self.x[1];
        self.x = [x, self.x[0]];
        self.y = [y, self.y[0]];
        y
    }
}

impl Slider {
    pub fn new(set: Slide) -> Self {
        let chain = |c: [f32; 4]| {
            c.map(|c| AllPass {
                c: c * c,
                ..Default::default()
            })
        };
        Self {
            set,
            hz: Smooth::new(set.hz, 20.0),
            mix: Smooth::new(set.mix, 5.0),
            phase: 0.0,
            real: chain([0.692_387_8, 0.936_065_4, 0.988_229_5, 0.998_748_8]),
            imaginary: chain([0.402_192_1, 0.856_171_1, 0.972_291, 0.995_288_5]),
            late: 0.0,
        }
    }
}

impl Effect for Slider {
    fn set_amount(&mut self, amount: f32) {
        self.hz.set(self.set.hz * amount);
        self.mix.set(self.set.mix * amount.sqrt());
    }
}

impl Block for Slider {
    fn process(&mut self, audio: &mut [f32]) {
        for x in audio {
            let real = self.late;
            self.late = self.real.iter_mut().fold(*x, |x, a| a.step(x));
            let imaginary = self.imaginary.iter_mut().fold(*x, |x, a| a.step(x));
            self.phase = (self.phase + self.hz.step() / RATE).fract();
            let (sin, cos) = (TAU * self.phase).sin_cos();
            // The unmoved part comes from the same all-pass, so the two do not cancel anywhere.
            *x = real + (real * cos + imaginary * sin - real) * self.mix.step();
        }
    }
    fn reset(&mut self) {
        for a in self.real.iter_mut().chain(&mut self.imaginary) {
            *a = AllPass {
                c: a.c,
                ..Default::default()
            };
        }
        self.late = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::testing::{level_at, sine};

    #[test]
    fn ring_leaves_only_sidebands() {
        let mut audio = sine(1000.0, 96_000);
        audio.iter_mut().for_each(|x| *x *= 0.3);
        // The drift spreads the sidebands by 3%, so compare a band around each.
        RingModulator::new(Ring { hz: 30.0, mix: 1.0 }).process(&mut audio);
        let around = |hz: f32| {
            (-3..=3)
                .map(|d| level_at(&audio[9600..], hz + d as f32 * 0.5))
                .fold(f32::MIN, f32::max)
        };
        assert!(
            around(970.0) > -20.0 && around(1030.0) > -20.0,
            "{} {}",
            around(970.0),
            around(1030.0)
        );
        assert!(around(1000.0) < around(1030.0) - 20.0, "{}", around(1000.0));
    }

    #[test]
    fn slide_moves_up_and_leaves_no_mirror_image() {
        for hz in [100.0, 1000.0, 8000.0] {
            let mut audio = sine(hz, 96_000);
            Slider::new(Slide { hz: 35.0, mix: 1.0 }).process(&mut audio);
            let at = |hz| level_at(&audio[9600..], hz);
            assert!((at(hz + 35.0) + 3.0).abs() < 0.3, "{hz}: {}", at(hz + 35.0));
            assert!(at(hz - 35.0) < -43.0, "{hz}: {}", at(hz - 35.0));
            assert!(at(hz) < -43.0, "{hz}: {}", at(hz));
        }
    }
}
