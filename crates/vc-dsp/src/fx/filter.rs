//! Filters whose settings may move while audio runs.

use super::Effect;
use super::parts::{Wander, sweep};
use crate::{Block, RATE};
use serde::{Deserialize, Serialize};
use std::f32::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Shape {
    LowPass,
    HighPass,
    BandPass,
    Bell,
    LowShelf,
    HighShelf,
}

/// Second-order state-variable filter (Simper's trapezoidal form): unlike a biquad it stays calm when retuned.
#[derive(Clone, Copy, Debug)]
pub struct Svf {
    a: [f32; 3],
    m: [f32; 3],
    s: [f32; 2],
}

impl Svf {
    pub fn new(shape: Shape, hz: f32, q: f32, db: f32) -> Self {
        let mut f = Self {
            a: [0.0; 3],
            m: [0.0; 3],
            s: [0.0; 2],
        };
        f.tune(shape, hz, q, db);
        f
    }

    /// `db` only matters to the bell and the shelves.
    pub fn tune(&mut self, shape: Shape, hz: f32, q: f32, db: f32) {
        let mut g = (PI * hz.clamp(1.0, 0.49 * RATE) / RATE).tan();
        let mut k = 1.0 / q;
        let a = 10f32.powf(db / 40.0);
        self.m = match shape {
            Shape::LowPass => [0.0, 0.0, 1.0],
            Shape::HighPass => [1.0, -k, -1.0],
            Shape::BandPass => [0.0, k, 0.0],
            Shape::Bell => {
                k /= a;
                [1.0, k * (a * a - 1.0), 0.0]
            }
            Shape::LowShelf => {
                g /= a.sqrt();
                [1.0, k * (a - 1.0), a * a - 1.0]
            }
            Shape::HighShelf => {
                g *= a.sqrt();
                [a * a, k * (1.0 - a) * a, 1.0 - a * a]
            }
        };
        let a1 = 1.0 / (1.0 + g * (g + k));
        self.a = [a1, g * a1, g * g * a1];
    }

    pub fn step(&mut self, x: f32) -> f32 {
        let v3 = x - self.s[1];
        let v1 = self.a[0] * self.s[0] + self.a[1] * v3;
        let v2 = self.s[1] + self.a[1] * self.s[0] + self.a[2] * v3;
        self.s = [2.0 * v1 - self.s[0], 2.0 * v2 - self.s[1]];
        self.m[0] * x + self.m[1] * v1 + self.m[2] * v2
    }

    pub fn clear(&mut self) {
        self.s = [0.0; 2];
    }
}

pub fn in_series(filters: &mut [Svf], x: f32) -> f32 {
    filters.iter_mut().fold(x, |x, f| f.step(x))
}

/// Q of section `i` out of `n` that together make a Butterworth filter.
fn butterworth(i: usize, n: usize) -> f32 {
    0.5 / (PI * (2 * i + 1) as f32 / (4 * n) as f32).cos()
}

/// Keeps `low_hz..high_hz`. `sections` of 12 dB per octave on each side, at most 4.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Band {
    pub low_hz: f32,
    pub high_hz: f32,
    pub sections: usize,
}

const OPEN: (f32, f32) = (20.0, 18_000.0);

pub struct BandFilter {
    set: Band,
    low: [Svf; 4],
    high: [Svf; 4],
}

impl BandFilter {
    pub fn new(set: Band) -> Self {
        let any = Svf::new(Shape::LowPass, 1000.0, 0.7, 0.0);
        let mut f = Self {
            set: Band {
                sections: set.sections.clamp(1, 4),
                ..set
            },
            low: [any; 4],
            high: [any; 4],
        };
        f.set_amount(1.0);
        f
    }
}

impl Effect for BandFilter {
    fn set_amount(&mut self, amount: f32) {
        let n = self.set.sections;
        // Opening the band, rather than mixing in the dry sound, avoids notches half-way.
        let low = sweep(OPEN.0, self.set.low_hz.max(OPEN.0), amount);
        let high = sweep(OPEN.1, self.set.high_hz.min(OPEN.1), amount);
        for i in 0..n {
            self.low[i].tune(Shape::HighPass, low, butterworth(i, n), 0.0);
            self.high[i].tune(Shape::LowPass, high, butterworth(i, n), 0.0);
        }
    }
}

impl Block for BandFilter {
    fn process(&mut self, audio: &mut [f32]) {
        for f in self.low[..self.set.sections]
            .iter_mut()
            .chain(&mut self.high[..self.set.sections])
        {
            for x in audio.iter_mut() {
                *x = f.step(*x);
            }
        }
    }
    fn reset(&mut self) {
        self.low
            .iter_mut()
            .chain(&mut self.high)
            .for_each(Svf::clear);
    }
}

/// One bell or shelf.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tone {
    pub shape: Shape,
    pub hz: f32,
    pub q: f32,
    pub db: f32,
}

pub struct ToneFilter {
    set: Tone,
    filter: Svf,
}

impl ToneFilter {
    pub fn new(set: Tone) -> Self {
        Self {
            set,
            filter: Svf::new(set.shape, set.hz, set.q, set.db),
        }
    }
}

impl Effect for ToneFilter {
    fn set_amount(&mut self, amount: f32) {
        self.filter.tune(
            self.set.shape,
            self.set.hz,
            self.set.q,
            self.set.db * amount,
        );
    }
}

impl Block for ToneFilter {
    fn process(&mut self, audio: &mut [f32]) {
        for x in audio {
            *x = self.filter.step(*x);
        }
    }
    fn reset(&mut self) {
        self.filter.clear();
    }
}

/// A steep low-pass that drifts at random between two corners, like sound through moving water.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Murk {
    pub low_hz: f32,
    pub high_hz: f32,
    pub q: f32,
    /// How often it changes direction.
    pub rate_hz: f32,
}

const MURK_STEP: usize = 16;

pub struct MurkFilter {
    set: Murk,
    amount: f32,
    wander: Wander,
    filters: [Svf; 2],
    tick: usize,
}

impl MurkFilter {
    pub fn new(set: Murk) -> Self {
        Self {
            set,
            amount: 1.0,
            wander: Wander::new(set.rate_hz, MURK_STEP, 3),
            filters: [Svf::new(Shape::LowPass, set.low_hz, 0.7, 0.0); 2],
            tick: 0,
        }
    }
}

impl Effect for MurkFilter {
    fn set_amount(&mut self, amount: f32) {
        self.amount = amount;
    }
}

impl Block for MurkFilter {
    fn process(&mut self, audio: &mut [f32]) {
        for x in audio {
            if self.tick == 0 {
                let corner = sweep(
                    self.set.low_hz,
                    self.set.high_hz,
                    0.5 + 0.5 * self.wander.step(),
                );
                let hz = sweep(OPEN.1, corner, self.amount);
                // The resonance belongs to the second section, so the slope below it stays smooth.
                self.filters[0].tune(Shape::LowPass, hz, 0.6, 0.0);
                self.filters[1].tune(Shape::LowPass, hz, sweep(0.7, self.set.q, self.amount), 0.0);
            }
            self.tick = (self.tick + 1) % MURK_STEP;
            *x = in_series(&mut self.filters, *x);
        }
    }
    fn reset(&mut self) {
        self.filters.iter_mut().for_each(Svf::clear);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::testing::{db, response};

    #[test]
    fn band_keeps_the_middle_and_cuts_the_sides() {
        let band = || {
            BandFilter::new(Band {
                low_hz: 300.0,
                high_hz: 3400.0,
                sections: 3,
            })
        };
        assert!(response(&mut band(), 1000.0).abs() < 0.3);
        assert!((response(&mut band(), 300.0) + 3.0).abs() < 0.3);
        assert!((response(&mut band(), 3400.0) + 3.0).abs() < 0.3);
        // 36 dB per octave.
        assert!(response(&mut band(), 150.0) < -33.0);
        assert!(response(&mut band(), 7000.0) < -33.0);
    }

    #[test]
    fn band_at_zero_is_open() {
        let mut band = BandFilter::new(Band {
            low_hz: 300.0,
            high_hz: 3400.0,
            sections: 3,
        });
        band.set_amount(0.0);
        for hz in [60.0, 1000.0, 15_000.0] {
            assert!(response(&mut band, hz).abs() < 0.3, "{hz}");
        }
    }

    #[test]
    fn tones_boost_what_they_say() {
        let tone = |shape, hz| {
            ToneFilter::new(Tone {
                shape,
                hz,
                q: 0.7,
                db: 6.0,
            })
        };
        assert!((response(&mut tone(Shape::Bell, 1800.0), 1800.0) - 6.0).abs() < 0.1);
        assert!(response(&mut tone(Shape::Bell, 1800.0), 60.0).abs() < 0.2);
        assert!((response(&mut tone(Shape::LowShelf, 500.0), 50.0) - 6.0).abs() < 0.2);
        assert!(response(&mut tone(Shape::LowShelf, 500.0), 8000.0).abs() < 0.2);
        assert!((response(&mut tone(Shape::HighShelf, 2000.0), 15_000.0) - 6.0).abs() < 0.2);
        assert!(response(&mut tone(Shape::HighShelf, 2000.0), 100.0).abs() < 0.2);
    }

    #[test]
    fn murk_moves_between_its_corners() {
        let mut murk = MurkFilter::new(Murk {
            low_hz: 500.0,
            high_hz: 1000.0,
            q: 0.7,
            rate_hz: 3.0,
        });
        // Level of a 2 kHz tone in 20 ms windows: one to two octaves above the corner at 24 dB per octave.
        let tone: Vec<f32> = (0..480_000)
            .map(|i| (i as f32 * 2000.0 / RATE * 2.0 * PI).sin())
            .collect();
        let mut out = tone.clone();
        murk.process(&mut out);
        let levels: Vec<f32> = out[9600..].chunks(960).map(|w| db(w) - db(&tone)).collect();
        let (low, high) = levels
            .iter()
            .fold((f32::MAX, f32::MIN), |(l, h), &v| (l.min(v), h.max(v)));
        assert!(
            high < -22.0 && low > -50.0 && high - low > 10.0,
            "{low} {high}"
        );
    }
}
